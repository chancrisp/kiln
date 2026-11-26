//! The ODS writer: `mimetype` first and stored, the manifest, and
//! `content.xml` with number and date styles. The same workbook always gives
//! the same bytes.

use std::collections::HashMap;
use std::fmt::Write as _;

use super::sheet_names;
use crate::book::{
    serial_to_ymd, split_serial, Cell, DatePattern, NumFmt, Part, Sheet, TimePattern, Value,
    Workbook,
};
use crate::xml::{escape, escape_attr};
use crate::zipped::Writer;

const MIMETYPE: &str = "application/vnd.oasis.opendocument.spreadsheet";

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2"><manifest:file-entry manifest:full-path="/" manifest:version="1.2" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>
"#;

/// A column width in inches from one in characters: the other way from the
/// reader's `chars_of`.
fn inches_of(chars: f32) -> f32 {
    (chars * 7.0 + 5.0) / 96.0
}

/// The styles that the cells and columns of a workbook use.
#[derive(Default)]
struct Styles {
    formats: Vec<NumFmt>,
    format_ids: HashMap<NumFmt, usize>,
    widths: Vec<u32>,
}

impl Styles {
    /// The index of the style for `fmt`.
    fn format(&mut self, fmt: &NumFmt) -> usize {
        if let Some(&id) = self.format_ids.get(fmt) {
            return id;
        }
        let id = self.formats.len();
        self.formats.push(fmt.clone());
        self.format_ids.insert(fmt.clone(), id);
        id
    }

    /// The index of the column style for a width in characters.
    fn width(&mut self, chars: f32) -> usize {
        let key = chars.to_bits();
        if let Some(i) = self.widths.iter().position(|w| *w == key) {
            return i;
        }
        self.widths.push(key);
        self.widths.len() - 1
    }
}

/// Writes a workbook as an ODS file. A workbook with no sheet gets one empty
/// sheet, because a file must have one.
pub fn write(book: &Workbook) -> Vec<u8> {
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
    let mut styles = Styles::default();
    let mut body = String::new();
    for (sheet, name) in sheets.iter().zip(&names) {
        table(&mut body, sheet, name, &mut styles);
    }

    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:number="urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" office:version="1.2"><office:automatic-styles>"#,
    );
    for (i, bits) in styles.widths.iter().enumerate() {
        let _ = write!(
            xml,
            r#"<style:style style:name="co{i}" style:family="table-column"><style:table-column-properties style:column-width="{:.4}in" fo:break-before="auto"/></style:style>"#,
            inches_of(f32::from_bits(*bits))
        );
    }
    for (i, fmt) in styles.formats.iter().enumerate() {
        data_style(&mut xml, i, fmt);
        let _ = write!(
            xml,
            r#"<style:style style:name="ce{i}" style:family="table-cell" style:data-style-name="N{i}"/>"#
        );
    }
    xml.push_str("</office:automatic-styles><office:body><office:spreadsheet>");
    xml.push_str(&body);
    xml.push_str("</office:spreadsheet></office:body></office:document-content>\n");

    let mut zip = Writer::new();
    zip.stored("mimetype", MIMETYPE.as_bytes());
    zip.deflated("META-INF/manifest.xml", MANIFEST.as_bytes());
    zip.deflated("content.xml", xml.as_bytes());
    zip.finish()
}

fn data_style(out: &mut String, i: usize, fmt: &NumFmt) {
    let number = |decimals: u8, grouping: bool| {
        format!(
            r#"<number:number number:decimal-places="{decimals}" number:min-integer-digits="1"{}/>"#,
            if grouping {
                r#" number:grouping="true""#
            } else {
                ""
            }
        )
    };
    match fmt {
        NumFmt::Fixed {
            decimals,
            thousands,
        } => {
            let _ = write!(
                out,
                r#"<number:number-style style:name="N{i}">{}</number:number-style>"#,
                number(*decimals, *thousands)
            );
        }
        NumFmt::Percent { decimals } => {
            let _ = write!(
                out,
                r#"<number:percentage-style style:name="N{i}">{}<number:text>%</number:text></number:percentage-style>"#,
                number(*decimals, false)
            );
        }
        NumFmt::Currency { symbol, decimals } => {
            let _ = write!(
                out,
                r#"<number:currency-style style:name="N{i}"><number:currency-symbol>{}</number:currency-symbol>{}</number:currency-style>"#,
                escape(symbol),
                number(*decimals, true)
            );
        }
        NumFmt::General | NumFmt::Text => {}
        date_or_time => {
            let parts = date_or_time.date_time_parts().unwrap_or_default();
            let has_date = parts
                .iter()
                .any(|p| matches!(p, Part::Year(_) | Part::Month(_) | Part::Day(_)));
            let tag = if has_date { "date-style" } else { "time-style" };
            let _ = write!(out, r#"<number:{tag} style:name="N{i}">"#);
            for part in parts {
                match part {
                    Part::Year(long) => {
                        out.push_str(if long {
                            r#"<number:year number:style="long"/>"#
                        } else {
                            "<number:year/>"
                        });
                    }
                    Part::Month(n) => out.push_str(match n {
                        1 => "<number:month/>",
                        2 => r#"<number:month number:style="long"/>"#,
                        3 => r#"<number:month number:textual="true"/>"#,
                        _ => r#"<number:month number:style="long" number:textual="true"/>"#,
                    }),
                    Part::Day(long) => out.push_str(if long {
                        r#"<number:day number:style="long"/>"#
                    } else {
                        "<number:day/>"
                    }),
                    Part::Hour(long) => out.push_str(if long {
                        r#"<number:hours number:style="long"/>"#
                    } else {
                        "<number:hours/>"
                    }),
                    Part::Minute => out.push_str(r#"<number:minutes number:style="long"/>"#),
                    Part::Second => out.push_str(r#"<number:seconds number:style="long"/>"#),
                    Part::AmPm => out.push_str("<number:am-pm/>"),
                    Part::Text(t) => {
                        let _ = write!(out, "<number:text>{}</number:text>", escape(t));
                    }
                }
            }
            let _ = write!(out, "</number:{tag}>");
        }
    }
}

fn table(out: &mut String, sheet: &Sheet, name: &str, styles: &mut Styles) {
    let _ = write!(out, r#"<table:table table:name="{}">"#, escape_attr(name));
    if sheet.col_widths.is_empty() {
        out.push_str("<table:table-column/>");
    }
    for width in &sheet.col_widths {
        match width {
            Some(w) => {
                let _ = write!(
                    out,
                    r#"<table:table-column table:style-name="co{}"/>"#,
                    styles.width(*w)
                );
            }
            None => out.push_str("<table:table-column/>"),
        }
    }
    let blank = |row: &Vec<Cell>| row.iter().all(|c| c.value == Value::Empty);
    let mut i = 0;
    while i < sheet.rows.len() {
        let row = &sheet.rows[i];
        if blank(row) {
            let run = sheet.rows[i..].iter().take_while(|r| blank(r)).count();
            out.push_str("<table:table-row");
            if run > 1 {
                let _ = write!(out, r#" table:number-rows-repeated="{run}""#);
            }
            out.push_str("><table:table-cell/></table:table-row>");
            i += run;
            continue;
        }
        out.push_str("<table:table-row>");
        let end = row
            .iter()
            .rposition(|c| c.value != Value::Empty)
            .map_or(0, |p| p + 1);
        let mut c = 0;
        while c < end {
            if row[c].value == Value::Empty {
                let run = row[c..end]
                    .iter()
                    .take_while(|x| x.value == Value::Empty)
                    .count();
                if run > 1 {
                    let _ = write!(
                        out,
                        r#"<table:table-cell table:number-columns-repeated="{run}"/>"#
                    );
                } else {
                    out.push_str("<table:table-cell/>");
                }
                c += run;
            } else {
                cell(out, &row[c], styles);
                c += 1;
            }
        }
        out.push_str("</table:table-row>");
        i += 1;
    }
    if sheet.rows.is_empty() {
        out.push_str("<table:table-row><table:table-cell/></table:table-row>");
    }
    out.push_str("</table:table>");
}

/// The paragraphs of `text`, with runs of spaces, tabs and line ends spelled
/// the way ODF needs them.
fn paragraphs(text: &str) -> String {
    let mut out = String::new();
    for line in text.split('\n') {
        out.push_str("<text:p>");
        let mut chars = line.chars().filter(|c| *c != '\r').peekable();
        let mut at_start = true;
        let mut plain = String::new();
        while let Some(c) = chars.next() {
            match c {
                ' ' => {
                    let mut run = 1usize;
                    while chars.next_if_eq(&' ').is_some() {
                        run += 1;
                    }
                    if at_start {
                        out.push_str(&escape(&plain));
                        plain.clear();
                        let _ = write!(out, r#"<text:s text:c="{run}"/>"#);
                    } else if run == 1 {
                        plain.push(' ');
                    } else {
                        plain.push(' ');
                        out.push_str(&escape(&plain));
                        plain.clear();
                        let _ = write!(out, r#"<text:s text:c="{}"/>"#, run - 1);
                    }
                }
                '\t' => {
                    out.push_str(&escape(&plain));
                    plain.clear();
                    out.push_str("<text:tab/>");
                }
                c => plain.push(c),
            }
            at_start = false;
        }
        out.push_str(&escape(&plain));
        out.push_str("</text:p>");
    }
    out
}

fn cell(out: &mut String, cell: &Cell, styles: &mut Styles) {
    let text_cell = |out: &mut String, s: &str| {
        let _ = write!(
            out,
            r#"<table:table-cell office:value-type="string">{}</table:table-cell>"#,
            paragraphs(s)
        );
    };
    let (serial, is_date) = match (&cell.value, &cell.format) {
        (Value::DateTime(n), _) => (*n, true),
        (Value::Number(n), f) if f.is_date_time() => (*n, true),
        _ => (0.0, false),
    };
    match &cell.value {
        Value::Empty => out.push_str("<table:table-cell/>"),
        Value::Text(s) | Value::Error(s) => text_cell(out, s),
        Value::Bool(b) => {
            let word = if *b { "true" } else { "false" };
            let _ = write!(
                out,
                r#"<table:table-cell office:value-type="boolean" office:boolean-value="{word}"><text:p>{}</text:p></table:table-cell>"#,
                word.to_ascii_uppercase()
            );
        }
        _ if is_date && serial.is_finite() && serial.abs() < 3_000_000.0 => {
            let fmt = if cell.format.is_date_time() {
                cell.format.clone()
            } else if serial.fract() == 0.0 {
                NumFmt::Date(DatePattern::Iso)
            } else {
                NumFmt::DateTime(DatePattern::Iso, TimePattern::Hms)
            };
            let shown = Cell {
                value: Value::DateTime(serial),
                format: fmt.clone(),
            }
            .shown();
            let (day, secs) = split_serial(serial);
            let attrs = if matches!(fmt, NumFmt::Time(_)) {
                let hours = day * 24 + secs / 3600;
                format!(
                    r#"office:value-type="time" office:time-value="PT{hours:02}H{:02}M{:02}S""#,
                    secs / 60 % 60,
                    secs % 60
                )
            } else {
                let (y, m, d) = serial_to_ymd(day);
                let time = if secs != 0 || matches!(fmt, NumFmt::DateTime(..)) {
                    format!("T{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
                } else {
                    String::new()
                };
                format!(
                    r#"office:value-type="date" office:date-value="{y:04}-{m:02}-{d:02}{time}""#
                )
            };
            let id = styles.format(&fmt);
            let _ = write!(
                out,
                r#"<table:table-cell table:style-name="ce{id}" {attrs}><text:p>{}</text:p></table:table-cell>"#,
                escape(&shown)
            );
        }
        Value::Number(n) | Value::DateTime(n) if n.is_finite() => {
            let kind = if matches!(cell.format, NumFmt::Percent { .. }) {
                "percentage"
            } else {
                "float"
            };
            let style = match cell.format {
                NumFmt::General | NumFmt::Text => String::new(),
                _ => format!(r#" table:style-name="ce{}""#, styles.format(&cell.format)),
            };
            let _ = write!(
                out,
                r#"<table:table-cell{style} office:value-type="{kind}" office:value="{n}"><text:p>{}</text:p></table:table-cell>"#,
                escape(&cell.shown())
            );
        }
        Value::Number(_) | Value::DateTime(_) => text_cell(out, "#NUM!"),
    }
}
