//! ODS: a streaming reader on quick-xml. The writer is in `ods_write`.
//!
//! Repeated rows and columns stay counted, not expanded, until a cell with a
//! value follows them, so that the 1,048,576 empty rows that LibreOffice
//! writes after the data cost nothing.

use std::collections::HashMap;

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

pub use super::ods_write::write;
use super::{attr, damaged, doctype_refused, push_text, trim, Meter};
use crate::book::{Cell, DatePattern, NumFmt, Sheet, TimePattern, Value, Workbook};
use crate::error::{Error, Result};
use crate::limits::MAX_SHEET_COLUMNS;
use crate::zipped::Archive;

/// Columns that a sheet's widths are kept for.
const MAX_COLS: u64 = MAX_SHEET_COLUMNS as u64;

/// Reads a workbook from the bytes of an ODS file.
pub fn read(bytes: &[u8], cancel: &dyn Fn() -> bool) -> Result<Workbook> {
    read_with(bytes, Meter::new(cancel))
}

pub(crate) fn read_with(bytes: &[u8], meter: Meter) -> Result<Workbook> {
    let mut zip = Archive::open(bytes)?;
    if let Some(manifest) = zip.read("META-INF/manifest.xml")? {
        check_manifest(&manifest)?;
    }
    let mut walker = Walker::new(meter);
    if let Some(styles) = zip.read("styles.xml")? {
        walker.walk(&styles)?;
    }
    let content = zip
        .read("content.xml")?
        .ok_or_else(|| Error::Damaged("the content part is missing".into()))?;
    walker.walk(&content)?;
    Ok(Workbook {
        sheets: walker.sheets,
    })
}

/// An encrypted part names its encryption in the manifest.
fn check_manifest(xml: &[u8]) -> Result<()> {
    let mut rd = Reader::from_reader(xml);
    loop {
        match rd.read_event().map_err(damaged)? {
            Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == "encryption-data" => {
                return Err(Error::Protected);
            }
            Event::DocType(_) => return Err(doctype_refused()),
            Event::Eof => return Ok(()),
            _ => {}
        }
    }
}

/// The days that an ISO date, with an optional time, is after day zero of
/// the 1900 system.
fn parse_date_value(s: &str) -> Option<f64> {
    let date = super::csv::parse_iso_date(s.get(..10)?)?;
    let Some(time) = s.get(10..).filter(|t| !t.is_empty()) else {
        return Some(date);
    };
    let time = time.strip_prefix('T')?;
    let mut parts = time.splitn(3, ':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next().unwrap_or("0").parse().ok()?;
    let s: f64 = parts
        .next()
        .map(|v| v.trim_end_matches('Z'))
        .unwrap_or("0")
        .parse()
        .ok()?;
    Some(date + (h * 3600.0 + m * 60.0 + s) / 86_400.0)
}

/// The fraction of a day that an ISO duration such as `PT12H30M00S` is.
fn parse_time_value(s: &str) -> Option<f64> {
    let rest = s.strip_prefix("PT")?;
    let (mut secs, mut num) = (0.0f64, String::new());
    for c in rest.chars() {
        match c {
            '0'..='9' | '.' => num.push(c),
            'H' | 'M' | 'S' => {
                let n: f64 = num.parse().ok()?;
                secs += n * match c {
                    'H' => 3600.0,
                    'M' => 60.0,
                    _ => 1.0,
                };
                num.clear();
            }
            _ => return None,
        }
    }
    Some(secs / 86_400.0)
}

/// Inches in an ODF length such as `0.4374in`, `2.5cm`, `25mm` or `36pt`.
fn inches(len: &str) -> Option<f32> {
    let len = len.trim();
    let split = len.find(|c: char| c.is_ascii_alphabetic())?;
    let n: f32 = len[..split].parse().ok()?;
    Some(match &len[split..] {
        "in" => n,
        "cm" => n / 2.54,
        "mm" => n / 25.4,
        "pt" => n / 72.0,
        _ => return None,
    })
}

/// A column width in characters, from one in inches: the other way from
/// [`super::ods_write::inches_of`].
fn chars_of(inches: f32) -> f32 {
    ((inches * 96.0 - 5.0) / 7.0).max(0.0)
}

/// A number or date style being read: its kind and the Excel-style format
/// code that its parts add up to.
struct DataStyle {
    name: String,
    percentage: bool,
    code: String,
    /// Where the text inside the current element goes.
    target: Target,
    buf: String,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Target {
    None,
    Literal,
    Symbol,
}

struct StyleDef {
    family: String,
    name: String,
}

#[derive(Default)]
struct CellState {
    repeat: u64,
    kind: String,
    value: Option<String>,
    date: Option<String>,
    time: Option<String>,
    boolean: Option<String>,
    string: Option<String>,
    style: Option<String>,
    covered: bool,
    text: String,
    paragraphs: usize,
}

#[derive(Default)]
struct SheetState {
    name: String,
    rows: Vec<Vec<Cell>>,
    widths: Vec<Option<f32>>,
    pending_rows: u64,
    col_cursor: u64,
    col_defaults: Vec<(u64, u64, String)>,
}

#[derive(Default)]
struct RowState {
    cells: Vec<Cell>,
    pending_cols: u64,
    repeat: u64,
    /// Bytes of text in `cells`, for charging a repeated row.
    text: u64,
}

struct Walker<'a> {
    meter: Meter<'a>,
    sheets: Vec<Sheet>,
    data_styles: HashMap<String, NumFmt>,
    /// Cell style name to (data style name, parent style name).
    cell_styles: HashMap<String, (Option<String>, Option<String>)>,
    col_widths: HashMap<String, f32>,
}

impl<'a> Walker<'a> {
    fn new(meter: Meter<'a>) -> Walker<'a> {
        Walker {
            meter,
            sheets: Vec::new(),
            data_styles: HashMap::new(),
            cell_styles: HashMap::new(),
            col_widths: HashMap::new(),
        }
    }

    /// The number format that the cell style `name` gives, through its parents.
    fn format_of(&self, name: &str) -> Option<NumFmt> {
        let mut current = name;
        for _ in 0..8 {
            let (data, parent) = self.cell_styles.get(current)?;
            if let Some(f) = data.as_ref().and_then(|d| self.data_styles.get(d)) {
                return Some(f.clone());
            }
            current = parent.as_deref()?;
        }
        None
    }

    fn walk(&mut self, xml: &[u8]) -> Result<()> {
        let mut rd = Reader::from_reader(xml);
        let mut data: Option<DataStyle> = None;
        let mut style: Option<StyleDef> = None;
        let mut sheet: Option<SheetState> = None;
        let mut nested_tables = 0usize;
        let mut row: Option<RowState> = None;
        let mut cell: Option<CellState> = None;
        let (mut in_p, mut annotation) = (false, 0usize);
        loop {
            let event = rd.read_event().map_err(damaged)?;
            self.meter.tick()?;
            let is_empty = matches!(event, Event::Empty(_));
            match &event {
                Event::DocType(_) => return Err(doctype_refused()),
                Event::Eof => return Ok(()),
                Event::Start(e) | Event::Empty(e) => {
                    let name = e.name();
                    let name = name.as_ref();
                    // Styles.
                    if let Some(ds) = data.as_mut() {
                        data_style_part(ds, name, e, is_empty);
                        continue;
                    }
                    match name {
                        "number:number-style"
                        | "number:percentage-style"
                        | "number:currency-style"
                        | "number:date-style"
                        | "number:time-style"
                        | "number:text-style"
                        | "number:boolean-style" => {
                            let ds = DataStyle {
                                name: attr(e, "style:name").unwrap_or_default(),
                                percentage: name == "number:percentage-style",
                                code: String::new(),
                                target: Target::None,
                                buf: String::new(),
                            };
                            if is_empty {
                                self.data_styles
                                    .insert(ds.name, NumFmt::from_code(&ds.code));
                            } else {
                                data = Some(ds);
                            }
                            continue;
                        }
                        "style:style" => {
                            let def = StyleDef {
                                family: attr(e, "style:family").unwrap_or_default(),
                                name: attr(e, "style:name").unwrap_or_default(),
                            };
                            if def.family == "table-cell" {
                                self.cell_styles.insert(
                                    def.name.clone(),
                                    (
                                        attr(e, "style:data-style-name"),
                                        attr(e, "style:parent-style-name"),
                                    ),
                                );
                            }
                            if !is_empty {
                                style = Some(def);
                            }
                            continue;
                        }
                        "style:table-column-properties" => {
                            if let (Some(def), Some(w)) = (
                                &style,
                                attr(e, "style:column-width").as_deref().and_then(inches),
                            ) {
                                if def.family == "table-column" {
                                    self.col_widths.insert(def.name.clone(), w);
                                }
                            }
                            continue;
                        }
                        _ => {}
                    }
                    // The body.
                    if name == "table:table" {
                        if sheet.is_some() {
                            nested_tables += usize::from(!is_empty);
                        } else if is_empty {
                            self.finish_sheet(SheetState {
                                name: attr(e, "table:name").unwrap_or_default(),
                                ..Default::default()
                            });
                        } else {
                            sheet = Some(SheetState {
                                name: attr(e, "table:name").unwrap_or_default(),
                                ..Default::default()
                            });
                        }
                        continue;
                    }
                    let Some(sh) = sheet.as_mut() else { continue };
                    if nested_tables > 0 {
                        continue;
                    }
                    match name {
                        "table:table-column" => self.column(sh, e),
                        "table:table-row" => {
                            let state = RowState {
                                repeat: repeat_of(e, "table:number-rows-repeated"),
                                ..Default::default()
                            };
                            if is_empty {
                                self.finish_row(sh, state)?;
                            } else {
                                row = Some(state);
                            }
                        }
                        "table:table-cell" | "table:covered-table-cell" => {
                            let Some(r) = row.as_mut() else { continue };
                            let state = CellState {
                                repeat: repeat_of(e, "table:number-columns-repeated"),
                                kind: attr(e, "office:value-type").unwrap_or_default(),
                                value: attr(e, "office:value"),
                                date: attr(e, "office:date-value"),
                                time: attr(e, "office:time-value"),
                                boolean: attr(e, "office:boolean-value"),
                                string: attr(e, "office:string-value"),
                                style: attr(e, "table:style-name"),
                                covered: name == "table:covered-table-cell",
                                ..Default::default()
                            };
                            if is_empty {
                                self.finish_cell(sh, r, state)?;
                            } else {
                                cell = Some(state);
                            }
                        }
                        "office:annotation" if !is_empty => annotation += 1,
                        "text:p" | "text:h" if cell.is_some() && annotation == 0 => {
                            if let Some(c) = cell.as_mut() {
                                if c.paragraphs > 0 {
                                    c.text.push('\n');
                                }
                                c.paragraphs += 1;
                            }
                            in_p = !is_empty;
                        }
                        "text:s" if in_p && annotation == 0 => {
                            let n = attr(e, "text:c")
                                .and_then(|v| v.parse::<usize>().ok())
                                .unwrap_or(1)
                                .min(1 << 16);
                            // The spaces are text that is stored.
                            self.meter.add_text(n as u64)?;
                            if let Some(c) = cell.as_mut() {
                                c.text.extend(std::iter::repeat_n(' ', n));
                            }
                        }
                        "text:tab" if in_p && annotation == 0 => {
                            if let Some(c) = cell.as_mut() {
                                c.text.push('\t');
                            }
                        }
                        "text:line-break" if in_p && annotation == 0 => {
                            if let Some(c) = cell.as_mut() {
                                c.text.push('\n');
                            }
                        }
                        _ => {}
                    }
                }
                Event::End(e) => {
                    let name = e.name();
                    let name = name.as_ref();
                    if let Some(ds) = data.as_mut() {
                        if name.starts_with("number:") && name.ends_with("-style") {
                            if let Some(done) = data.take() {
                                let mut code = done.code;
                                if done.percentage {
                                    code.push('%');
                                }
                                self.data_styles.insert(done.name, NumFmt::from_code(&code));
                            }
                        } else {
                            data_style_end(ds, name);
                        }
                        continue;
                    }
                    match name {
                        "style:style" => style = None,
                        "office:annotation" => annotation = annotation.saturating_sub(1),
                        "text:p" | "text:h" => in_p = false,
                        // Inside a nested table the outer cell and row stay open.
                        "table:table-cell" | "table:covered-table-cell" if nested_tables == 0 => {
                            if let (Some(sh), Some(r), Some(c)) =
                                (sheet.as_mut(), row.as_mut(), cell.take())
                            {
                                self.finish_cell(sh, r, c)?;
                            }
                        }
                        "table:table-row" if nested_tables == 0 => {
                            if let (Some(sh), Some(r)) = (sheet.as_mut(), row.take()) {
                                self.finish_row(sh, r)?;
                            }
                        }
                        "table:table" => {
                            if nested_tables > 0 {
                                nested_tables -= 1;
                            } else if let Some(sh) = sheet.take() {
                                self.finish_sheet(sh);
                            }
                        }
                        _ => {}
                    }
                }
                other => {
                    if let Some(ds) = data.as_mut() {
                        if ds.target != Target::None {
                            push_text(other, &mut ds.buf);
                        }
                    } else if in_p && annotation == 0 {
                        if let Some(c) = cell.as_mut() {
                            push_text(other, &mut c.text);
                        }
                    }
                }
            }
        }
    }

    fn column(&mut self, sh: &mut SheetState, e: &BytesStart<'_>) {
        let n = repeat_of(e, "table:number-columns-repeated");
        let start = sh.col_cursor;
        let room = MAX_COLS.saturating_sub(start).min(n);
        let width = attr(e, "table:style-name").and_then(|s| self.col_widths.get(&s).copied());
        if let (Some(w), true) = (width, room > 0) {
            let end = (start + room) as usize;
            if sh.widths.len() < end {
                sh.widths.resize(end, None);
            }
            for slot in &mut sh.widths[start as usize..end] {
                *slot = Some(chars_of(w));
            }
        }
        if let Some(style) = attr(e, "table:default-cell-style-name") {
            if sh.col_defaults.len() >= MAX_SHEET_COLUMNS {
                sh.col_cursor = start.saturating_add(n);
                return;
            }
            sh.col_defaults.push((start, n, style));
        }
        sh.col_cursor = start.saturating_add(n);
    }

    fn finish_cell(&mut self, sh: &SheetState, row: &mut RowState, c: CellState) -> Result<()> {
        let col = row.cells.len() as u64 + row.pending_cols;
        let style = c.style.clone().or_else(|| {
            // The defaults are in column order, so the one that holds `col` is
            // the last that starts at or before it.
            let at = sh
                .col_defaults
                .partition_point(|(start, _, _)| *start <= col);
            at.checked_sub(1)
                .map(|i| &sh.col_defaults[i])
                .filter(|(start, n, _)| col - start < *n)
                .map(|(_, _, s)| s.clone())
        });
        let format = style.as_deref().and_then(|s| self.format_of(s));
        let cell = if c.covered {
            Cell::default()
        } else {
            cell_of(&c, format)
        };
        if cell.value == Value::Empty {
            row.pending_cols = row.pending_cols.saturating_add(c.repeat);
            return Ok(());
        }
        let gap = std::mem::take(&mut row.pending_cols);
        self.meter.add(gap.saturating_add(c.repeat))?;
        if let Value::Text(t) = &cell.value {
            let bytes = (t.len() as u64).saturating_mul(c.repeat);
            self.meter.add_text(bytes)?;
            row.text = row.text.saturating_add(bytes);
        }
        row.cells
            .resize(row.cells.len() + gap as usize, Cell::default());
        row.cells
            .extend(std::iter::repeat_n(cell, c.repeat as usize));
        Ok(())
    }

    fn finish_row(&mut self, sh: &mut SheetState, row: RowState) -> Result<()> {
        if row.cells.is_empty() {
            sh.pending_rows = sh.pending_rows.saturating_add(row.repeat);
            return Ok(());
        }
        let pending = std::mem::take(&mut sh.pending_rows);
        self.meter.add(pending)?;
        sh.rows
            .extend(std::iter::repeat_n(Vec::new(), pending as usize));
        self.meter
            .add((row.cells.len() as u64).saturating_mul(row.repeat))?;
        self.meter
            .add_text(row.text.saturating_mul(row.repeat.saturating_sub(1)))?;
        for _ in 1..row.repeat {
            sh.rows.push(row.cells.clone());
        }
        sh.rows.push(row.cells);
        Ok(())
    }

    fn finish_sheet(&mut self, mut sh: SheetState) {
        trim(&mut sh.rows, &mut sh.widths);
        self.sheets.push(Sheet {
            name: sh.name,
            rows: sh.rows,
            col_widths: sh.widths,
        });
    }
}

fn repeat_of(e: &BytesStart<'_>, key: &str) -> u64 {
    attr(e, key)
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(1)
}

fn cell_of(c: &CellState, format: Option<NumFmt>) -> Cell {
    let number = |s: &Option<String>| s.as_deref().and_then(|v| v.parse::<f64>().ok());
    match c.kind.as_str() {
        "float" | "currency" | "percentage" => match number(&c.value) {
            Some(n) => Cell {
                value: Value::Number(n),
                format: format.unwrap_or(if c.kind == "percentage" {
                    NumFmt::Percent { decimals: 0 }
                } else {
                    NumFmt::General
                }),
            },
            None => Cell::default(),
        },
        "date" => match c.date.as_deref().and_then(parse_date_value) {
            Some(n) => Cell {
                value: Value::DateTime(n),
                format: match format {
                    Some(f) if f.is_date_time() => f,
                    _ if n.fract() == 0.0 => NumFmt::Date(DatePattern::Iso),
                    _ => NumFmt::DateTime(DatePattern::Iso, TimePattern::Hms),
                },
            },
            // A date that the serial numbers cannot hold, such as one before
            // 1900, keeps the text that the file shows.
            None => match c.text.trim() {
                "" => Cell::default(),
                shown => Cell {
                    value: Value::Text(shown.to_string()),
                    format: NumFmt::General,
                },
            },
        },
        "time" => match c.time.as_deref().and_then(parse_time_value) {
            Some(n) => Cell {
                value: Value::DateTime(n),
                format: match format {
                    Some(f) if f.is_date_time() => f,
                    _ => NumFmt::Time(TimePattern::Hms),
                },
            },
            None => Cell::default(),
        },
        "boolean" => Cell {
            value: Value::Bool(matches!(c.boolean.as_deref(), Some("true"))),
            format: NumFmt::General,
        },
        _ => {
            let text = c.string.clone().unwrap_or_else(|| c.text.clone());
            if text.is_empty() && c.kind != "string" {
                Cell::default()
            } else {
                Cell {
                    value: Value::Text(text),
                    format: format.filter(|f| *f == NumFmt::Text).unwrap_or_default(),
                }
            }
        }
    }
}

/// Adds the part of a number or date style that `name` is to its code.
fn data_style_part(ds: &mut DataStyle, name: &str, e: &BytesStart<'_>, is_empty: bool) {
    let long = attr(e, "number:style").as_deref() == Some("long");
    let textual = attr(e, "number:textual").as_deref() == Some("true");
    match name {
        "number:number" | "number:scientific-number" => {
            let decimals = attr(e, "number:decimal-places")
                .or_else(|| attr(e, "number:min-decimal-places"))
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0)
                .min(15);
            ds.code
                .push_str(if attr(e, "number:grouping").as_deref() == Some("true") {
                    "#,##0"
                } else {
                    "0"
                });
            if decimals > 0 {
                ds.code.push('.');
                ds.code.extend(std::iter::repeat_n('0', decimals));
            }
            if name == "number:scientific-number" {
                ds.code.push_str("E+00");
            }
        }
        "number:fraction" => ds.code.push_str("# ?/?"),
        "number:year" => ds.code.push_str(if long { "yyyy" } else { "yy" }),
        "number:month" => ds.code.push_str(match (textual, long) {
            (true, true) => "mmmm",
            (true, false) => "mmm",
            (false, true) => "mm",
            (false, false) => "m",
        }),
        "number:day" => ds.code.push_str(if long { "dd" } else { "d" }),
        "number:hours" => ds.code.push_str(if long { "hh" } else { "h" }),
        "number:minutes" => ds.code.push_str("mm"),
        "number:seconds" => ds.code.push_str("ss"),
        "number:am-pm" => ds.code.push_str("AM/PM"),
        "number:text" if !is_empty => {
            ds.target = Target::Literal;
            ds.buf.clear();
        }
        "number:currency-symbol" if !is_empty => {
            ds.target = Target::Symbol;
            ds.buf.clear();
        }
        _ => {}
    }
}

fn data_style_end(ds: &mut DataStyle, name: &str) {
    match (name, ds.target) {
        ("number:text", Target::Literal) => {
            let text = ds.buf.replace('"', "");
            ds.code.push_str(&format!("\"{text}\""));
            ds.target = Target::None;
        }
        ("number:currency-symbol", Target::Symbol) => {
            let symbol: String = ds.buf.chars().filter(|c| !matches!(c, ']' | '-')).collect();
            ds.code.push_str(&format!("[${symbol}-409]"));
            ds.target = Target::None;
        }
        _ => {}
    }
}
