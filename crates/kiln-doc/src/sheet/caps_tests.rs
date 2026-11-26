//! The caps of the readers, with small caps so that the tests stay cheap.

use super::{ods, xls, xlsx, Meter};
use crate::error::Error;
use crate::zipped::Writer;

fn never() -> bool {
    false
}

fn xlsx_with(strings: Option<&str>, sheet: &str) -> Vec<u8> {
    let mut zip = Writer::new();
    zip.deflated(
        "xl/workbook.xml",
        br#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="One" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
    );
    zip.deflated(
        "xl/_rels/workbook.xml.rels",
        br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
    );
    if let Some(s) = strings {
        zip.deflated("xl/sharedStrings.xml", s.as_bytes());
    }
    zip.deflated(
        "xl/worksheets/sheet1.xml",
        format!(
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{sheet}</sheetData></worksheet>"#
        )
        .as_bytes(),
    );
    zip.finish()
}

fn ods_with(table: &str) -> Vec<u8> {
    let mut zip = Writer::new();
    zip.stored(
        "mimetype",
        b"application/vnd.oasis.opendocument.spreadsheet",
    );
    zip.deflated(
        "content.xml",
        format!(
            r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:spreadsheet>{table}</office:spreadsheet></office:body></office:document-content>"#
        )
        .as_bytes(),
    );
    zip.finish()
}

#[test]
fn shared_string_fan_out_is_charged_per_cell() {
    let big = "x".repeat(1000);
    let strings = format!(
        r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>{big}</t></si></sst>"#
    );
    let cells: String = (1..=100)
        .map(|n| format!(r#"<row r="{n}"><c r="A{n}" t="s"><v>0</v></c></row>"#))
        .collect();
    let bytes = xlsx_with(Some(&strings), &cells);
    let cancel = never;
    // 100 cells of 1,000 bytes are 100,000 bytes of text.
    let small = Meter::with_caps(&cancel, 1_000_000, 10_000);
    assert!(matches!(
        xlsx::read_with(&bytes, small),
        Err(Error::TooLarge(_))
    ));
    let roomy = Meter::with_caps(&cancel, 1_000_000, 1_000_000);
    assert!(xlsx::read_with(&bytes, roomy).is_ok());
}

#[test]
fn text_s_spaces_are_charged() {
    let cell = r#"<table:table-cell office:value-type="string" xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"><text:p>a<text:s text:c="1000"/><text:s text:c="1000"/><text:s text:c="1000"/></text:p></table:table-cell>"#;
    let bytes = ods_with(&format!(
        r#"<table:table table:name="S"><table:table-row>{cell}</table:table-row></table:table>"#
    ));
    let cancel = never;
    let small = Meter::with_caps(&cancel, 1_000_000, 2_000);
    assert!(matches!(
        ods::read_with(&bytes, small),
        Err(Error::TooLarge(_))
    ));
    let roomy = Meter::with_caps(&cancel, 1_000_000, 100_000);
    let book = ods::read_with(&bytes, roomy).unwrap();
    assert_eq!(book.sheets[0].rows[0][0].shown().len(), 3001);
}

#[test]
fn repeated_text_is_charged_for_every_copy() {
    let ns = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0""#;
    let text = "y".repeat(100);
    let cols = format!(
        r#"<table:table table:name="C" {ns}><table:table-row><table:table-cell table:number-columns-repeated="1000" office:value-type="string"><text:p>{text}</text:p></table:table-cell></table:table-row></table:table>"#
    );
    let rows = format!(
        r#"<table:table table:name="R" {ns}><table:table-row table:number-rows-repeated="1000"><table:table-cell office:value-type="string"><text:p>{text}</text:p></table:table-cell></table:table-row></table:table>"#
    );
    let cancel = never;
    for table in [cols, rows] {
        let bytes = ods_with(&table);
        let small = Meter::with_caps(&cancel, 1_000_000, 50_000);
        assert!(matches!(
            ods::read_with(&bytes, small),
            Err(Error::TooLarge(_))
        ));
        let roomy = Meter::with_caps(&cancel, 1_000_000, 500_000);
        assert!(ods::read_with(&bytes, roomy).is_ok());
    }
}

#[test]
fn xlsx_row_padding_is_counted() {
    let bytes = xlsx_with(None, r#"<row r="5000"><c r="A5000"><v>1</v></c></row>"#);
    let cancel = never;
    let small = Meter::with_caps(&cancel, 1_000, 1_000_000);
    assert!(matches!(
        xlsx::read_with(&bytes, small),
        Err(Error::TooLarge(_))
    ));
    let roomy = Meter::with_caps(&cancel, 10_000, 1_000_000);
    assert_eq!(
        xlsx::read_with(&bytes, roomy).unwrap().sheets[0].rows.len(),
        5000
    );
}

#[test]
fn small_cell_caps_apply_to_xlsx_and_xls() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let cancel = never;
    for (name, read) in [
        ("sample.xlsx", xlsx::read_with as fn(&[u8], Meter) -> _),
        ("sample.xls", xls::read_with),
    ] {
        let bytes = std::fs::read(root.join(name)).unwrap();
        let small = Meter::with_caps(&cancel, 3, 1_000_000);
        assert!(
            matches!(read(&bytes, small), Err(Error::TooLarge(_))),
            "{name}"
        );
        let roomy = Meter::with_caps(&cancel, 100, 1_000_000);
        assert!(read(&bytes, roomy).is_ok(), "{name}");
    }
}

#[test]
fn repeated_xlsx_column_ranges_cost_nothing() {
    let cols = r#"<col min="1" max="16384" width="20"/>"#.repeat(20_000);
    let xml = format!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cols>{cols}</cols><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData></worksheet>"#
    );
    let mut zip = Writer::new();
    zip.deflated(
        "xl/workbook.xml",
        br#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="One" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
    );
    zip.deflated(
        "xl/_rels/workbook.xml.rels",
        br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
    );
    zip.deflated("xl/worksheets/sheet1.xml", xml.as_bytes());
    let bytes = zip.finish();
    let cancel = never;
    let start = std::time::Instant::now();
    let book = xlsx::read_with(&bytes, Meter::new(&cancel)).unwrap();
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(book.sheets[0].rows[0].len(), 1);
}

#[test]
fn xlsx_column_ranges_listed_out_of_order_keep_their_widths() {
    let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cols><col min="3" max="3" width="20"/><col min="1" max="2" width="30"/></cols><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData></worksheet>"#;
    let mut zip = Writer::new();
    zip.deflated(
        "xl/workbook.xml",
        br#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="One" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
    );
    zip.deflated(
        "xl/_rels/workbook.xml.rels",
        br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
    );
    zip.deflated("xl/worksheets/sheet1.xml", xml.as_bytes());
    let bytes = zip.finish();
    let cancel = never;
    let book = xlsx::read_with(&bytes, Meter::new(&cancel)).unwrap();
    let widths = &book.sheets[0].col_widths;
    assert_eq!(widths.len(), 3, "{widths:?}");
    let w = |i: usize| widths[i].unwrap();
    assert!((w(0) - w(1)).abs() < 1e-3 && w(0) > w(2), "{widths:?}");
}

#[test]
fn a_date_before_1900_keeps_its_shown_text() {
    let ns = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0""#;
    let bytes = ods_with(&format!(
        r#"<table:table table:name="D" {ns}><table:table-row><table:table-cell office:value-type="date" office:date-value="1850-03-04"><text:p>4 March 1850</text:p></table:table-cell></table:table-row></table:table>"#
    ));
    let cancel = never;
    let book = ods::read_with(&bytes, Meter::new(&cancel)).unwrap();
    assert_eq!(book.sheets[0].rows[0][0].shown(), "4 March 1850");
    let bytes = xlsx_with(
        None,
        r#"<row r="1"><c r="A1" t="d"><v>1850-03-04</v></c></row>"#,
    );
    let book = xlsx::read_with(&bytes, Meter::new(&cancel)).unwrap();
    assert_eq!(book.sheets[0].rows[0][0].shown(), "1850-03-04");
}
