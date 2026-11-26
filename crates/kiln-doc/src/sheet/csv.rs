//! CSV: delimiter sniffing, invariant number and ISO date recognition, and
//! a writer that shows cells as they look.

use std::path::{Path, PathBuf};

use super::Meter;
use crate::book::{
    render_date_time, split_serial, ymd_to_serial, Cell, DatePattern, NumFmt, Sheet, TimePattern,
    Value, Workbook,
};
use crate::error::{Error, Result};
use crate::text;

/// Bytes of the text that the delimiter is sniffed from.
const SNIFF_BYTES: usize = 64 * 1024;
const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

// ---- reading -------------------------------------------------------------------------

/// Reads a CSV file as a workbook of one sheet. The text is decoded as for a
/// TXT file, and the delimiter is the one of comma, semicolon, tab and pipe
/// that splits the first 64 KB most evenly.
pub fn read(bytes: &[u8], cancel: &dyn Fn() -> bool) -> Result<Workbook> {
    let text = text::decode(bytes);
    let mut meter = Meter::new(cancel);
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(sniff(&text))
        .from_reader(text.as_bytes());
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    for record in reader.records() {
        let record = record.map_err(|e| Error::Damaged(e.to_string()))?;
        meter.add(record.len() as u64)?;
        meter.tick()?;
        let mut row: Vec<Cell> = record.iter().map(parse_cell).collect();
        while row.last().is_some_and(|c| c.value == Value::Empty) {
            row.pop();
        }
        rows.push(row);
    }
    while rows.last().is_some_and(Vec::is_empty) {
        rows.pop();
    }
    Ok(Workbook {
        sheets: vec![Sheet {
            name: "Sheet1".into(),
            rows,
            col_widths: Vec::new(),
        }],
    })
}

/// The delimiter that gives the most lines the same, non-zero number of
/// fields in the first 64 KB; a comma when none does.
fn sniff(text: &str) -> u8 {
    let mut end = text.len().min(SNIFF_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let cut = end < text.len();
    let mut sample = &text[..end];
    if cut {
        // The last line is probably cut short.
        if let Some(nl) = sample.rfind('\n') {
            sample = &sample[..nl + 1];
        }
    }
    let mut best = (b',', (0usize, 0usize));
    for cand in b",;\t|".iter().copied() {
        let mut counts: Vec<usize> = Vec::new();
        let (mut quoted, mut n, mut any) = (false, 0usize, false);
        for b in sample.bytes() {
            match b {
                b'"' => {
                    quoted = !quoted;
                    any = true;
                }
                b'\n' if !quoted => {
                    counts.push(n);
                    n = 0;
                    any = false;
                }
                c if c == cand && !quoted => {
                    n += 1;
                    any = true;
                }
                b'\r' => {}
                _ => any = true,
            }
        }
        if any {
            counts.push(n);
        }
        let mut tally: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
        for &k in counts.iter().filter(|&&k| k > 0) {
            *tally.entry(k).or_default() += 1;
        }
        let score = tally
            .into_iter()
            .map(|(k, lines)| (lines, k))
            .max()
            .unwrap_or((0, 0));
        if score > best.1 {
            best = (cand, score);
        }
    }
    best.0
}

/// The cell for one CSV field: empty, a number in invariant form, an ISO date
/// or text.
pub(crate) fn parse_cell(field: &str) -> Cell {
    if field.is_empty() {
        return Cell::default();
    }
    if let Some(n) = parse_number(field) {
        return Cell {
            value: Value::Number(n),
            format: NumFmt::General,
        };
    }
    if let Some(serial) = parse_iso_date(field) {
        let format = if field.len() == 10 {
            NumFmt::Date(DatePattern::Iso)
        } else if field.len() == 16 {
            NumFmt::DateTime(DatePattern::Iso, TimePattern::Hm)
        } else {
            NumFmt::DateTime(DatePattern::Iso, TimePattern::Hms)
        };
        return Cell {
            value: Value::DateTime(serial),
            format,
        };
    }
    Cell {
        value: Value::Text(field.to_string()),
        format: NumFmt::General,
    }
}

/// A number written as `-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?`, with
/// at most 15 digits, so that no digit is lost. "06" is not a number.
fn parse_number(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    let digits = |from: usize| b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let mut i = usize::from(b.first() == Some(&b'-'));
    let int = digits(i);
    if int == 0 || (b[i] == b'0' && int > 1) {
        return None;
    }
    let mut count = int;
    i += int;
    if b.get(i) == Some(&b'.') {
        let frac = digits(i + 1);
        if frac == 0 {
            return None;
        }
        count += frac;
        i += 1 + frac;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let exp = digits(i);
        if exp == 0 || exp > 3 {
            return None;
        }
        i += exp;
    }
    if i != b.len() || count > 15 {
        return None;
    }
    s.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// The serial number of `yyyy-mm-dd`, optionally followed by a space or `T`
/// and `hh:mm` or `hh:mm:ss`.
pub(crate) fn parse_iso_date(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    let num = |from: usize, len: usize| -> Option<i64> {
        let part = b.get(from..from + len)?;
        part.iter()
            .all(u8::is_ascii_digit)
            .then(|| part.iter().fold(0, |n, d| n * 10 + i64::from(d - b'0')))
    };
    if !matches!(b.len(), 10 | 16 | 19) || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let day = ymd_to_serial(num(0, 4)?, num(5, 2)?, num(8, 2)?)?;
    if b.len() == 10 {
        return Some(day);
    }
    if !matches!(b[10], b' ' | b'T') || b[13] != b':' {
        return None;
    }
    let (h, m) = (num(11, 2)?, num(14, 2)?);
    let sec = if b.len() == 19 {
        if b[16] != b':' {
            return None;
        }
        num(17, 2)?
    } else {
        0
    };
    if h > 23 || m > 59 || sec > 59 {
        return None;
    }
    Some(day + (h * 3600 + m * 60 + sec) as f64 / 86_400.0)
}

// ---- writing -----------------------------------------------------------------------------

/// A cell's text for a CSV file: its text as shown, but with every date and
/// time in ISO form, so that the file reads back the same anywhere.
fn csv_text(cell: &Cell) -> String {
    let serial = match (&cell.value, &cell.format) {
        (Value::DateTime(n), _) => *n,
        (Value::Number(n), f) if f.is_date_time() => *n,
        _ => return cell.shown(),
    };
    if !serial.is_finite() || serial.abs() > 3_000_000.0 {
        return cell.shown();
    }
    let (_, secs) = split_serial(serial);
    let parts = match (&cell.format, secs) {
        (NumFmt::Time(_), _) => TimePattern::Hms.parts().to_vec(),
        (NumFmt::Date(_), _) => DatePattern::Iso.parts().to_vec(),
        (_, 0) => DatePattern::Iso.parts().to_vec(),
        _ => [
            DatePattern::Iso.parts(),
            &[crate::book::Part::Text(" ")],
            TimePattern::Hms.parts(),
        ]
        .concat(),
    };
    render_date_time(serial, &parts, false)
}

/// Writes the sheets of `book` as CSV files. One sheet goes to `out`;
/// several go to `out-1.csv`, `out-2.csv` and so on, in the folder of `out`.
/// Each file is UTF-8 with a byte order mark, comma separated, and a field
/// is quoted only where it must be. A workbook with no sheet writes one empty
/// file. It returns each file with the name of its sheet.
pub fn write(book: &Workbook, out: &Path) -> Result<Vec<(PathBuf, String)>> {
    let empty = Sheet {
        name: "Sheet1".into(),
        ..Default::default()
    };
    let sheets: Vec<&Sheet> = if book.sheets.is_empty() {
        vec![&empty]
    } else {
        book.sheets.iter().collect()
    };
    let stem = out
        .file_stem()
        .map_or_else(|| "out".to_string(), |s| s.to_string_lossy().into_owned());
    let ext = out
        .extension()
        .map_or_else(|| "csv".to_string(), |s| s.to_string_lossy().into_owned());
    let mut written = Vec::new();
    for (n, sheet) in sheets.iter().enumerate() {
        let path = if sheets.len() == 1 {
            out.to_path_buf()
        } else {
            out.with_file_name(format!("{stem}-{}.{ext}", n + 1))
        };
        std::fs::write(&path, csv_bytes(sheet)?)?;
        written.push((path, sheet.name.clone()));
    }
    Ok(written)
}

fn csv_bytes(sheet: &Sheet) -> Result<Vec<u8>> {
    let mut writer = csv::WriterBuilder::new()
        .has_headers(false)
        .flexible(true)
        .quote_style(csv::QuoteStyle::Necessary)
        .from_writer(BOM.to_vec());
    for row in &sheet.rows {
        writer
            .write_record(row.iter().map(csv_text))
            .map_err(|e| Error::Damaged(e.to_string()))?;
    }
    writer
        .into_inner()
        .map_err(|e| Error::Io(std::io::Error::other(e.to_string())))
}
