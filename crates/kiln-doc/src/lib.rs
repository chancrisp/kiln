//! Kiln's own document engine.
//!
//! This crate holds the document model and the guarded primitives that every
//! reader and writer is built on: zip, XML and text decoding, each with the
//! caps in [`limits`]. It opens no network connection and runs nothing that a
//! file contains.

pub mod book;
pub mod error;
#[doc(hidden)]
pub mod fuzzing;
pub mod limits;
pub mod media;
pub mod model;
pub mod normalise;
pub mod pdf;
pub mod read;
pub mod sheet;
pub mod text;
pub mod write;
pub mod xml;
pub mod zipped;

pub use book::Workbook;
pub use error::{Error, Result};
pub use model::{
    Align, Block, BlockLook, Border, Cell, CellLook, Document, Float, FloatContent, FontKind,
    Inline, Media, MediaId, MediaItem, Meta, Ordered, PageSetup, Rgb, RunLook, Running, RunningBit,
    RunningLine, Style, TabLeader, TabStop, Table, TableLook,
};

use std::path::{Path, PathBuf};

/// Reads the document at `path`, whose type is `ext` (for example `"md"`).
/// A file over [`limits::MAX_INPUT_BYTES`] is `TooLarge`. `cancel` is polled
/// while the file is read.
pub fn read_document(path: &Path, ext: &str, cancel: &dyn Fn() -> bool) -> Result<Document> {
    if std::fs::metadata(path)?.len() > limits::MAX_INPUT_BYTES {
        return Err(Error::TooLarge("the input file"));
    }
    let bytes = std::fs::read(path)?;
    let base = path.parent().map(|p| {
        if p.as_os_str().is_empty() {
            Path::new(".")
        } else {
            p
        }
    });
    read::read(&bytes, ext, base, cancel)
}

/// Writes `doc` to `out` as a file of the type `ext`.
pub fn write_document(doc: &Document, ext: &str, out: &Path) -> Result<()> {
    write_document_with(doc, ext, out, &|| false)
}

/// As [`write_document`], polling `cancel` between pictures where the format
/// converts them.
pub fn write_document_with(
    doc: &Document,
    ext: &str,
    out: &Path,
    cancel: &dyn Fn() -> bool,
) -> Result<()> {
    let bytes = write::write_with(doc, ext, cancel)?;
    std::fs::write(out, bytes)?;
    Ok(())
}

/// Writes `doc` to `out` as a PDF. The file is made beside `out` and moved
/// into place, so a cancelled or failed run leaves no partial file, and an
/// `out` that was already there stays as it was. `cancel` is polled as in
/// [`pdf::to_pdf`], which also says what a PDF keeps and drops.
pub fn to_pdf(doc: &Document, out: &Path, cancel: &dyn Fn() -> bool) -> Result<()> {
    to_pdf_reporting(doc, out, cancel).map(|_| ())
}

/// [`to_pdf`], and the number of pictures left out for the budgets, their alt
/// text kept (see [`pdf::to_pdf_reporting`]).
pub fn to_pdf_reporting(doc: &Document, out: &Path, cancel: &dyn Fn() -> bool) -> Result<usize> {
    let (bytes, left_out) = pdf::to_pdf_reporting(doc, cancel)?;
    let mut name = out.as_os_str().to_os_string();
    name.push(".kiln-part");
    let part = PathBuf::from(name);
    let written = std::fs::write(&part, &bytes).and_then(|()| std::fs::rename(&part, out));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&part);
        return Err(e.into());
    }
    Ok(left_out)
}

/// Reads the workbook at `path`, whose type is `ext`: `xlsx`, `ods`, `csv` or
/// `xls`.
pub fn read_book(path: &Path, ext: &str) -> Result<Workbook> {
    read_book_with(path, ext, &|| false)
}

/// Reads the workbook at `path` as [`read_book`] does, polling `cancel` as it
/// goes. A CSV file's one sheet is named after the file.
pub fn read_book_with(path: &Path, ext: &str, cancel: &dyn Fn() -> bool) -> Result<Workbook> {
    if std::fs::metadata(path)?.len() > limits::MAX_INPUT_BYTES {
        return Err(Error::TooLarge("the input file"));
    }
    let bytes = std::fs::read(path)?;
    let mut book = sheet::read(&bytes, ext, cancel)?;
    if ext.trim_start_matches('.').eq_ignore_ascii_case("csv") {
        if let (Some(sheet), Some(stem)) = (book.sheets.first_mut(), path.file_stem()) {
            sheet.name = stem.to_string_lossy().into_owned();
        }
    }
    Ok(book)
}

/// Writes `book` to `out` as a file of the type `ext`: `xlsx`, `ods` or
/// `csv`. A workbook of several sheets in CSV goes to `out-1.csv`,
/// `out-2.csv` and so on. It returns each file written with the name of its
/// sheet.
pub fn write_book(book: &Workbook, ext: &str, out: &Path) -> Result<Vec<(PathBuf, String)>> {
    match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "csv" => sheet::csv::write(book, out),
        other => {
            let bytes = sheet::write(book, other)?;
            std::fs::write(out, bytes)?;
            let name = book
                .sheets
                .first()
                .map(|s| s.name.clone())
                .unwrap_or_default();
            Ok(vec![(out.to_path_buf(), name)])
        }
    }
}

pub use sheet::table::to_document as book_as_document;
