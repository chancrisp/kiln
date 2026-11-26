//! XLSX: a streaming reader on quick-xml, and a writer on rust_xlsxwriter.

use std::collections::HashMap;

use quick_xml::events::Event;
use quick_xml::Reader;

use super::{attr, damaged, doctype_refused, push_text, sheet_names, trim, Meter, OLE_MAGIC};
use crate::book::{Cell, DatePattern, NumFmt, Sheet, TimePattern, Value, Workbook};
use crate::error::{Error, Result};
use crate::limits::MAX_SHEET_CELLS;
use crate::zipped::Archive;

/// Rows and columns that a sheet may hold, as Excel counts them.
const MAX_ROWS: usize = 1_048_576;
const MAX_COLS: usize = 16_384;
/// Days between the 1900 and the 1904 date system's day zero.
const OFFSET_1904: f64 = 1462.0;

// ---- reading -------------------------------------------------------------------

/// Reads a workbook from the bytes of an XLSX file.
pub fn read(bytes: &[u8], cancel: &dyn Fn() -> bool) -> Result<Workbook> {
    read_with(bytes, Meter::new(cancel))
}

pub(crate) fn read_with(bytes: &[u8], mut meter: Meter) -> Result<Workbook> {
    if bytes.starts_with(&OLE_MAGIC) {
        // An encrypted Office Open XML package is an OLE container.
        return Err(Error::Protected);
    }
    let mut zip = Archive::open(bytes)?;

    let top = match zip.read("_rels/.rels")? {
        Some(b) => relationships(&b)?,
        None => Vec::new(),
    };
    let book_path = top
        .iter()
        .find(|r| r.kind.ends_with("/officeDocument"))
        .map(|r| resolve("", &r.target))
        .unwrap_or_else(|| "xl/workbook.xml".to_string());
    let book_xml = zip
        .read(&book_path)?
        .ok_or_else(|| Error::Damaged("the workbook part is missing".into()))?;
    let base = book_path
        .rsplit_once('/')
        .map_or("", |(dir, _)| dir)
        .to_string();
    let rels_path = format!("{base}/_rels/{}.rels", file_name(&book_path));
    let rels = match zip.read(&rels_path)? {
        Some(b) => relationships(&b)?,
        None => Vec::new(),
    };
    let (refs, date1904) = parse_workbook(&book_xml)?;
    let part_of = |kind: &str, default: &str| {
        rels.iter()
            .find(|r| r.kind.ends_with(kind))
            .map(|r| resolve(&base, &r.target))
            .unwrap_or_else(|| default.to_string())
    };

    let strings = match zip.read(&part_of("/sharedStrings", "xl/sharedStrings.xml"))? {
        Some(b) => parse_shared_strings(&b, &mut meter)?,
        None => Vec::new(),
    };
    let styles = match zip.read(&part_of("/styles", "xl/styles.xml"))? {
        Some(b) => parse_styles(&b)?,
        None => Vec::new(),
    };

    let mut book = Workbook::default();
    for (n, (name, rid)) in refs.iter().enumerate() {
        meter.poll()?;
        let target = rels
            .iter()
            .find(|r| &r.id == rid)
            .map(|r| resolve(&base, &r.target))
            .unwrap_or_else(|| format!("{base}/worksheets/sheet{}.xml", n + 1));
        let xml = zip
            .read(&target)?
            .ok_or_else(|| Error::Damaged(format!("the sheet \"{name}\" is missing")))?;
        let (rows, col_widths) = parse_sheet(&xml, &strings, &styles, date1904, &mut meter)?;
        book.sheets.push(Sheet {
            name: name.clone(),
            rows,
            col_widths,
        });
    }
    Ok(book)
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The part that `target` names, relative to the folder `base`, as a name in
/// the zip file.
fn resolve(base: &str, target: &str) -> String {
    let joined = match target.strip_prefix('/') {
        Some(abs) => abs.to_string(),
        None if base.is_empty() => target.to_string(),
        None => format!("{base}/{target}"),
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

struct Relationship {
    id: String,
    kind: String,
    target: String,
}

fn relationships(xml: &[u8]) -> Result<Vec<Relationship>> {
    let mut out = Vec::new();
    let mut rd = Reader::from_reader(xml);
    loop {
        match rd.read_event().map_err(damaged)? {
            Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == "Relationship" => {
                if let (Some(id), Some(target)) = (attr(&e, "Id"), attr(&e, "Target")) {
                    out.push(Relationship {
                        id,
                        kind: attr(&e, "Type").unwrap_or_default(),
                        target,
                    });
                }
            }
            Event::DocType(_) => return Err(doctype_refused()),
            Event::Eof => return Ok(out),
            _ => {}
        }
    }
}

/// The sheets as (name, relationship id), and whether the workbook counts
/// days from 1904.
fn parse_workbook(xml: &[u8]) -> Result<(Vec<(String, String)>, bool)> {
    let mut sheets = Vec::new();
    let mut date1904 = false;
    let mut rd = Reader::from_reader(xml);
    loop {
        match rd.read_event().map_err(damaged)? {
            Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                "sheet" => {
                    let name = attr(&e, "name").unwrap_or_default();
                    let rid = attr(&e, "id").unwrap_or_default();
                    sheets.push((name, rid));
                }
                "workbookPr" => {
                    date1904 = matches!(attr(&e, "date1904").as_deref(), Some("1" | "true"));
                }
                _ => {}
            },
            Event::DocType(_) => return Err(doctype_refused()),
            Event::Eof => return Ok((sheets, date1904)),
            _ => {}
        }
    }
}

fn parse_shared_strings(xml: &[u8], meter: &mut Meter) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let (mut in_si, mut in_t, mut phonetic) = (false, false, 0usize);
    let mut rd = Reader::from_reader(xml);
    loop {
        let event = rd.read_event().map_err(damaged)?;
        meter.tick()?;
        match &event {
            Event::Start(e) => match e.local_name().as_ref() {
                "si" => {
                    in_si = true;
                    cur.clear();
                }
                "rPh" => phonetic += 1,
                "t" if in_si && phonetic == 0 => in_t = true,
                _ => {}
            },
            Event::Empty(e) if e.local_name().as_ref() == "si" => out.push(String::new()),
            Event::End(e) => match e.local_name().as_ref() {
                "si" => {
                    in_si = false;
                    meter.add_text(cur.len() as u64)?;
                    out.push(std::mem::take(&mut cur));
                    if out.len() as u64 > MAX_SHEET_CELLS {
                        return Err(Error::TooLarge("the file holds too many strings"));
                    }
                }
                "rPh" => phonetic = phonetic.saturating_sub(1),
                "t" => in_t = false,
                _ => {}
            },
            Event::DocType(_) => return Err(doctype_refused()),
            Event::Eof => return Ok(out),
            other if in_t => {
                push_text(other, &mut cur);
            }
            _ => {}
        }
    }
}

/// The number format of each cell format (`cellXfs`) in `styles.xml`.
fn parse_styles(xml: &[u8]) -> Result<Vec<NumFmt>> {
    let mut codes: HashMap<u32, String> = HashMap::new();
    let mut ids: Vec<u32> = Vec::new();
    let mut in_xfs = false;
    let mut rd = Reader::from_reader(xml);
    loop {
        match rd.read_event().map_err(damaged)? {
            Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                "numFmt" => {
                    if let (Some(id), Some(code)) = (attr(&e, "numFmtId"), attr(&e, "formatCode")) {
                        if let Ok(id) = id.parse() {
                            codes.insert(id, code);
                        }
                    }
                }
                "cellXfs" => in_xfs = true,
                "xf" if in_xfs => {
                    ids.push(
                        attr(&e, "numFmtId")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0),
                    );
                }
                _ => {}
            },
            Event::End(e) if e.local_name().as_ref() == "cellXfs" => in_xfs = false,
            Event::DocType(_) => return Err(doctype_refused()),
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(ids
        .into_iter()
        .map(|id| match codes.get(&id) {
            Some(code) => NumFmt::from_code(code),
            None => NumFmt::from_id(id).unwrap_or_default(),
        })
        .collect())
}

/// The zero-based column and row of a reference such as `AB12`.
fn parse_ref(r: &str) -> Option<(usize, usize)> {
    let split = r.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = r.split_at(split);
    if letters.is_empty() || letters.len() > 3 {
        return None;
    }
    let mut col = 0usize;
    for b in letters.bytes() {
        col = col * 26 + (b.to_ascii_uppercase().checked_sub(b'A')? as usize + 1);
    }
    let row: usize = digits.parse().ok()?;
    Some((col.checked_sub(1)?, row.checked_sub(1)?))
}

struct Pending {
    col: usize,
    kind: String,
    style: usize,
    value: String,
    inline: String,
}

/// The rows and the column widths of a sheet.
type Parsed = (Vec<Vec<Cell>>, Vec<Option<f32>>);

struct Context<'a> {
    strings: &'a [String],
    styles: &'a [NumFmt],
    date1904: bool,
}

fn parse_sheet(
    xml: &[u8],
    strings: &[String],
    styles: &[NumFmt],
    date1904: bool,
    meter: &mut Meter,
) -> Result<Parsed> {
    let ctx = Context {
        strings,
        styles,
        date1904,
    };
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    let mut widths: Vec<Option<f32>> = Vec::new();
    let mut row = 0usize;
    let mut next_row = 0usize;
    let mut next_col = 0usize;
    // The last column that a `col` range has given a width, and how many
    // columns a range listed out of order may still be checked against.
    let mut cols_done = 0usize;
    let mut behind_budget = MAX_COLS * 4;
    let mut cur: Option<Pending> = None;
    let (mut in_v, mut in_is, mut in_t) = (false, false, false);
    let mut rd = Reader::from_reader(xml);
    loop {
        let event = rd.read_event().map_err(damaged)?;
        meter.tick()?;
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                let is_empty = matches!(event, Event::Empty(_));
                match e.local_name().as_ref() {
                    "row" => {
                        row = attr(e, "r")
                            .and_then(|r| r.parse::<usize>().ok())
                            .map_or(next_row, |r| r.saturating_sub(1));
                        if row >= MAX_ROWS {
                            return Err(Error::Damaged("a row lies outside the sheet".into()));
                        }
                        next_row = row + 1;
                        next_col = 0;
                    }
                    "col" => {
                        let min = attr(e, "min").and_then(|v| v.parse::<usize>().ok());
                        let max = attr(e, "max").and_then(|v| v.parse::<usize>().ok());
                        let width = attr(e, "width").and_then(|v| v.parse::<f32>().ok());
                        if let (Some(min), Some(max), Some(width)) = (min, max, width) {
                            // Ranges are listed in order and do not overlap. The
                            // part of a range past the last column set is
                            // written, so a file that repeats a range costs
                            // nothing. The part before it (a range listed out of
                            // order) fills the columns still unset, as long as
                            // the checks of such parts stay within a budget.
                            let begin = min.max(1);
                            let last = max.min(MAX_COLS);
                            // The stored width includes the cell padding.
                            let shown = ((width * 7.0 - 5.0) / 7.0).max(0.0);
                            let fresh = begin.max(cols_done + 1);
                            if fresh <= last {
                                if widths.len() < last {
                                    widths.resize(last, None);
                                }
                                for slot in &mut widths[fresh - 1..last] {
                                    *slot = Some(shown);
                                }
                            }
                            let behind = last.min(cols_done);
                            if begin <= behind && behind - begin < behind_budget {
                                behind_budget -= behind - begin + 1;
                                for slot in &mut widths[begin - 1..behind] {
                                    slot.get_or_insert(shown);
                                }
                            }
                            cols_done = cols_done.max(last);
                        }
                    }
                    "c" => {
                        let col = attr(e, "r")
                            .and_then(|r| parse_ref(&r))
                            .map_or(next_col, |(c, _)| c);
                        let pending = Pending {
                            col,
                            kind: attr(e, "t").unwrap_or_default(),
                            style: attr(e, "s").and_then(|s| s.parse().ok()).unwrap_or(0),
                            value: String::new(),
                            inline: String::new(),
                        };
                        if is_empty {
                            finish_cell(pending, &ctx, row, &mut rows, &mut next_col, meter)?;
                        } else {
                            cur = Some(pending);
                        }
                    }
                    "v" if cur.is_some() && !is_empty => in_v = true,
                    "is" if cur.is_some() && !is_empty => in_is = true,
                    "t" if in_is && !is_empty => in_t = true,
                    _ => {}
                }
            }
            Event::End(ref e) => match e.local_name().as_ref() {
                "v" => in_v = false,
                "t" => in_t = false,
                "is" => in_is = false,
                "c" => {
                    if let Some(pending) = cur.take() {
                        finish_cell(pending, &ctx, row, &mut rows, &mut next_col, meter)?;
                    }
                }
                _ => {}
            },
            Event::DocType(_) => return Err(doctype_refused()),
            Event::Eof => break,
            ref other => {
                if let Some(p) = cur.as_mut() {
                    if in_v {
                        push_text(other, &mut p.value);
                    } else if in_t {
                        push_text(other, &mut p.inline);
                    }
                }
            }
        }
    }
    trim(&mut rows, &mut widths);
    Ok((rows, widths))
}

/// Whether a format shows a date, which the 1904 system moves; a time of day
/// alone is the same in both systems.
fn has_date(format: &NumFmt) -> bool {
    matches!(format, NumFmt::Date(_) | NumFmt::DateTime(..))
}

fn finish_cell(
    p: Pending,
    ctx: &Context,
    row: usize,
    rows: &mut Vec<Vec<Cell>>,
    next_col: &mut usize,
    meter: &mut Meter,
) -> Result<()> {
    let format = ctx.styles.get(p.style).cloned().unwrap_or_default();
    let raw = p.value.trim();
    let shared = match p.kind.as_str() {
        "s" => raw.parse::<usize>().ok().and_then(|i| ctx.strings.get(i)),
        _ => None,
    };
    // Every copy of a string that a cell keeps is charged.
    let stored = match p.kind.as_str() {
        "s" => shared.map_or(0, String::len),
        "str" => p.value.len(),
        "inlineStr" => p.inline.len(),
        _ => 0,
    };
    meter.add_text(stored as u64)?;
    let value = match p.kind.as_str() {
        "s" => shared.map_or(Value::Empty, |s| Value::Text(s.clone())),
        "str" => Value::Text(p.value.clone()),
        "inlineStr" => Value::Text(p.inline.clone()),
        "b" => Value::Bool(matches!(raw, "1" | "true")),
        "e" => Value::Error(raw.to_string()),
        // A date before 1900 has no serial number, so the text is kept.
        "d" => super::csv::parse_iso_date(raw).map_or_else(
            || match raw {
                "" => Value::Empty,
                shown => Value::Text(shown.to_string()),
            },
            Value::DateTime,
        ),
        _ => match raw.parse::<f64>() {
            Ok(n) if n.is_finite() && format.is_date_time() => {
                Value::DateTime(if ctx.date1904 && has_date(&format) {
                    n + OFFSET_1904
                } else {
                    n
                })
            }
            Ok(n) if n.is_finite() => Value::Number(n),
            _ => Value::Empty,
        },
    };
    *next_col = p.col + 1;
    if p.col >= MAX_COLS {
        return Err(Error::Damaged("a cell lies outside the sheet".into()));
    }
    if value == Value::Empty && format == NumFmt::General {
        // Nothing to keep, but the cell still moves the cursor.
        return Ok(());
    }
    if rows.len() <= row {
        // Each empty row that is added to reach this one costs a cell.
        meter.add((row + 1 - rows.len()) as u64)?;
        rows.resize_with(row + 1, Vec::new);
    }
    let cells = &mut rows[row];
    let cell = Cell { value, format };
    if p.col < cells.len() {
        cells[p.col] = cell;
    } else {
        meter.add((p.col - cells.len()) as u64 + 1)?;
        cells.resize(p.col, Cell::default());
        cells.push(cell);
    }
    Ok(())
}

// ---- writing ---------------------------------------------------------------------

fn write_error(e: rust_xlsxwriter::XlsxError) -> Error {
    Error::Unsupported(format!("the workbook cannot be written as XLSX: {e}"))
}

/// Text that Excel can store: no characters that XML cannot hold and at most
/// 32,767 characters.
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| {
            matches!(c, '\t' | '\n' | '\r') || (*c >= ' ' && !matches!(*c, '\u{FFFE}' | '\u{FFFF}'))
        })
        .take(32_767)
        .collect()
}

/// The number format code that a cell is written with, if it needs one.
fn code_of(cell: &Cell) -> Option<String> {
    match (&cell.value, &cell.format) {
        (Value::Number(_), NumFmt::General | NumFmt::Text) => None,
        (Value::Number(_), f) => Some(f.to_code()),
        (Value::DateTime(_), f) if f.is_date_time() => Some(f.to_code()),
        (Value::DateTime(n), f) => Some(match f {
            NumFmt::General | NumFmt::Text if n.fract() == 0.0 => {
                NumFmt::Date(DatePattern::Iso).to_code()
            }
            NumFmt::General | NumFmt::Text => {
                NumFmt::DateTime(DatePattern::Iso, TimePattern::Hms).to_code()
            }
            other => other.to_code(),
        }),
        _ => None,
    }
}

/// Writes a workbook as an XLSX file. A workbook with no sheet gets one
/// empty sheet, because a file must have one.
pub fn write(book: &Workbook) -> Result<Vec<u8>> {
    use rust_xlsxwriter::{DocProperties, ExcelDateTime, Format};

    let mut wb = rust_xlsxwriter::Workbook::new();
    // A fixed date, so that the same workbook always gives the same bytes.
    let created = ExcelDateTime::from_ymd(2000, 1, 1).map_err(write_error)?;
    wb.set_properties(&DocProperties::new().set_creation_datetime(&created));

    let empty = Sheet {
        name: "Sheet1".into(),
        ..Default::default()
    };
    let sheets: Vec<&Sheet> = if book.sheets.is_empty() {
        vec![&empty]
    } else {
        book.sheets.iter().collect()
    };
    let names = sheet_names(sheets.iter().map(|s| s.name.clone()));
    let mut formats: HashMap<String, Format> = HashMap::new();
    for (sheet, name) in sheets.iter().zip(names) {
        let ws = wb.add_worksheet();
        ws.set_name(name).map_err(write_error)?;
        for (c, width) in sheet.col_widths.iter().enumerate() {
            if let (Some(w), true) = (width, c < MAX_COLS) {
                ws.set_column_width(c as u16, f64::from(*w))
                    .map_err(write_error)?;
            }
        }
        for (r, cells) in sheet.rows.iter().enumerate() {
            if r >= MAX_ROWS || cells.len() > MAX_COLS {
                return Err(Error::Unsupported(
                    "a sheet is larger than an XLSX file allows".into(),
                ));
            }
            for (c, cell) in cells.iter().enumerate() {
                let (r, c) = (r as u32, c as u16);
                let format = code_of(cell).map(|code| {
                    formats
                        .entry(code.clone())
                        .or_insert_with(|| Format::new().set_num_format(code))
                });
                match (&cell.value, format) {
                    (Value::Empty, _) => continue,
                    // Excel stores no infinity or NaN.
                    (Value::Number(n) | Value::DateTime(n), _) if !n.is_finite() => {
                        ws.write_string(r, c, "#NUM!")
                    }
                    (Value::Number(n) | Value::DateTime(n), Some(f)) => {
                        ws.write_number_with_format(r, c, *n, f)
                    }
                    (Value::Number(n) | Value::DateTime(n), None) => ws.write_number(r, c, *n),
                    (Value::Text(s) | Value::Error(s), _) => ws.write_string(r, c, clean(s)),
                    (Value::Bool(b), _) => ws.write_boolean(r, c, *b),
                }
                .map_err(write_error)?;
            }
        }
    }
    wb.save_to_buffer().map_err(write_error)
}
