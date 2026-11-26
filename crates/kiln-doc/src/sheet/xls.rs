//! Legacy XLS, read for values only through calamine.
//!
//! calamine's XLS parser works on a file that anybody may have made, so it is
//! run inside `catch_unwind`: a panic in it becomes `Error::Damaged` and does
//! not end the job's thread.

use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};

use calamine::{Data, Reader, SheetType, Xls, XlsError};

use super::{Meter, OLE_MAGIC};
use crate::book::{Cell, DatePattern, NumFmt, Sheet, TimePattern, Value, Workbook};
use crate::error::{Error, Result};

fn map_error(e: XlsError) -> Error {
    match e {
        XlsError::Password => Error::Protected,
        XlsError::Io(e) => Error::Io(e),
        other => Error::Damaged(other.to_string()),
    }
}

/// Reads a workbook from the bytes of an XLS file: values, number kinds and
/// dates, with no formulas and no formatting beyond what calamine reports.
pub fn read(bytes: &[u8], cancel: &dyn Fn() -> bool) -> Result<Workbook> {
    read_with(bytes, Meter::new(cancel))
}

pub(crate) fn read_with(bytes: &[u8], meter: Meter) -> Result<Workbook> {
    if !bytes.starts_with(&OLE_MAGIC) {
        return Err(Error::Damaged("the file is not an XLS workbook".into()));
    }
    match catch_unwind(AssertUnwindSafe(|| read_inner(bytes, meter))) {
        Ok(result) => result,
        Err(_) => Err(Error::Damaged("the XLS file could not be read".into())),
    }
}

fn read_inner(bytes: &[u8], mut meter: Meter) -> Result<Workbook> {
    let mut xls: Xls<_> = Xls::new(Cursor::new(bytes)).map_err(map_error)?;
    let names: Vec<String> = xls
        .sheets_metadata()
        .iter()
        .filter(|s| s.typ == SheetType::WorkSheet)
        .map(|s| s.name.clone())
        .collect();
    let mut book = Workbook::default();
    for name in names {
        meter.poll()?;
        let range = xls.worksheet_range(&name).map_err(map_error)?;
        let (height, width) = range.get_size();
        let (first_row, first_col) = range
            .start()
            .map_or((0, 0), |(r, c)| (r as usize, c as usize));
        if (first_row + height) as u64 * (first_col + width) as u64 > meter.max_cells() {
            return Err(Error::TooLarge("the sheet holds too many cells"));
        }
        let mut rows: Vec<Vec<Cell>> = vec![Vec::new(); first_row];
        for source in range.rows() {
            meter.add((first_col + source.len()) as u64)?;
            let mut row = vec![Cell::default(); first_col];
            let text: u64 = source
                .iter()
                .map(|d| {
                    if let Data::String(s) = d {
                        s.len() as u64
                    } else {
                        0
                    }
                })
                .sum();
            meter.add_text(text)?;
            row.extend(source.iter().map(cell_of));
            rows.push(row);
        }
        let mut widths = Vec::new();
        super::trim(&mut rows, &mut widths);
        book.sheets.push(Sheet {
            name,
            rows,
            col_widths: Vec::new(),
        });
    }
    Ok(book)
}

fn cell_of(data: &Data) -> Cell {
    let plain = |value| Cell {
        value,
        format: NumFmt::General,
    };
    match data {
        Data::Empty => Cell::default(),
        Data::Int(i) => plain(Value::Number(*i as f64)),
        Data::Float(f) => plain(Value::Number(*f)),
        Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => {
            plain(Value::Text(s.clone()))
        }
        Data::Bool(b) => plain(Value::Bool(*b)),
        Data::Error(e) => plain(Value::Error(e.to_string())),
        Data::DateTime(dt) => {
            if dt.is_duration() {
                return Cell {
                    value: Value::DateTime(dt.as_f64()),
                    format: NumFmt::Time(TimePattern::Hms),
                };
            }
            if dt.as_f64().abs() < 1.0 {
                // A time of day alone has no date to convert.
                return Cell {
                    value: Value::DateTime(dt.as_f64()),
                    format: NumFmt::Time(TimePattern::Hms),
                };
            }
            // The date and time come out in the workbook's own date system.
            // Kiln keeps the 1900 system.
            let (y, m, d, h, mi, s, ms) = dt.to_ymd_hms_milli();
            let day = if (y, m, d) == (1900, 2, 29) {
                Some(60.0)
            } else {
                crate::book::ymd_to_serial(i64::from(y), i64::from(m), i64::from(d))
            };
            let secs = f64::from(h) * 3600.0
                + f64::from(mi) * 60.0
                + f64::from(s)
                + f64::from(ms) / 1000.0;
            match day {
                Some(day) if secs == 0.0 => Cell {
                    value: Value::DateTime(day),
                    format: NumFmt::Date(DatePattern::Iso),
                },
                Some(day) => Cell {
                    value: Value::DateTime(day + secs / 86_400.0),
                    format: NumFmt::DateTime(DatePattern::Iso, TimePattern::Hms),
                },
                None => plain(Value::Number(dt.as_f64())),
            }
        }
    }
}
