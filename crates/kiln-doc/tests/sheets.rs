//! Tests of the spreadsheet readers and writers.

#[path = "sheets/formats.rs"]
mod formats;

use std::path::PathBuf;
use std::time::Instant;

use kiln_doc::book::{Cell, DatePattern, NumFmt, Sheet, TimePattern, Value, Workbook};
use kiln_doc::zipped::Writer;
use kiln_doc::{read_book, read_book_with, sheet, write_book, Error};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn no_cancel() -> bool {
    false
}

fn read_bytes(bytes: &[u8], ext: &str) -> kiln_doc::Result<Workbook> {
    sheet::read(bytes, ext, &no_cancel)
}

pub fn cell(value: Value, format: NumFmt) -> Cell {
    Cell { value, format }
}

pub fn text(s: &str) -> Cell {
    cell(Value::Text(s.to_string()), NumFmt::General)
}

fn shown_rows(sheet: &Sheet) -> Vec<Vec<String>> {
    sheet
        .rows
        .iter()
        .map(|r| r.iter().map(Cell::shown).collect())
        .collect()
}

// ---- builders for hand-made files ------------------------------------------

fn xlsx_with(workbook_pr: &str, styles: &str, sheet_xml: &str) -> Vec<u8> {
    let mut zip = Writer::new();
    zip.deflated(
        "xl/workbook.xml",
        format!(
            r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">{workbook_pr}<sheets><sheet name="One" sheetId="1" r:id="rId1"/></sheets></workbook>"#
        )
        .as_bytes(),
    );
    zip.deflated(
        "xl/_rels/workbook.xml.rels",
        br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
    );
    zip.deflated("xl/styles.xml", styles.as_bytes());
    zip.deflated("xl/worksheets/sheet1.xml", sheet_xml.as_bytes());
    zip.finish()
}

fn sheet_xml(data: &str) -> String {
    format!(
        r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{data}</sheetData></worksheet>"#
    )
}

const PLAIN_STYLES: &str = r#"<?xml version="1.0"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="14"/></cellXfs></styleSheet>"#;

fn ods_with(tables: &str, manifest_extra: &str) -> Vec<u8> {
    let mut zip = Writer::new();
    zip.stored(
        "mimetype",
        b"application/vnd.oasis.opendocument.spreadsheet",
    );
    zip.deflated(
        "META-INF/manifest.xml",
        format!(
            r#"<?xml version="1.0"?><manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2"><manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/>{manifest_extra}</manifest:manifest>"#
        )
        .as_bytes(),
    );
    zip.deflated("content.xml", ods_content(tables).as_bytes());
    zip.finish()
}

fn ods_content(tables: &str) -> String {
    format!(
        r#"<?xml version="1.0"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:spreadsheet>{tables}</office:spreadsheet></office:body></office:document-content>"#
    )
}

// ---- the fixtures ----------------------------------------------------------

#[test]
fn fixture_sheets_agree() {
    for ext in ["xlsx", "ods", "csv"] {
        let book = read_book(&fixture(&format!("sample.{ext}")), ext).unwrap();
        let rows = &book.sheets[0].rows;
        let first: Vec<&Value> = rows[0].iter().map(|c| &c.value).collect();
        assert_eq!(
            first,
            [
                &Value::Text("Cone".into()),
                &Value::Text("Temperature".into()),
                &Value::Text("Glaze".into())
            ],
            "{ext}"
        );
        assert_eq!(rows[2][1].value, Value::Number(1222.0), "{ext}");
        assert_eq!(rows[2][2].value, Value::Text("glaze".into()), "{ext}");
    }
    let csv = read_book(&fixture("sample.csv"), "csv").unwrap();
    assert_eq!(csv.sheets[0].rows[1][0].value, Value::Text("06".into()));
    assert_eq!(csv.sheets[0].rows[2][0].value, Value::Number(6.0));
}

#[test]
fn xls_fixture_reads_values() {
    let book = read_book(&fixture("sample.xls"), "xls").unwrap();
    let rows = &book.sheets[0].rows;
    assert_eq!(rows[0][0].value, Value::Text("Cone".into()));
    assert_eq!(rows[0][2].value, Value::Text("Glaze".into()));
    assert_eq!(rows[2][1].value, Value::Number(1222.0));
}

#[test]
fn damaged_xls_is_an_error_and_not_a_panic() {
    let bytes = std::fs::read(fixture("sample.xls")).unwrap();
    for cut in [8, 600] {
        assert!(read_bytes(&bytes[..cut], "xls").is_err(), "cut at {cut}");
    }
    for cut in [bytes.len() / 2, bytes.len() - 100] {
        // Whatever comes back, nothing panics.
        let _ = read_bytes(&bytes[..cut], "xls");
    }
    let mut scrambled = bytes.clone();
    for (i, b) in scrambled.iter_mut().enumerate().skip(512) {
        *b ^= (i as u8).wrapping_mul(31);
    }
    let _ = read_bytes(&scrambled, "xls");
    assert!(matches!(
        read_bytes(b"this is not a workbook", "xls"),
        Err(Error::Damaged(_))
    ));
}

// ---- round trips -----------------------------------------------------------

fn sample_book() -> Workbook {
    let date = cell(Value::DateTime(44927.0), NumFmt::Date(DatePattern::Iso));
    let stamp = cell(
        Value::DateTime(44927.75),
        NumFmt::DateTime(DatePattern::Iso, TimePattern::Hms),
    );
    let first = Sheet {
        name: "Glaze, one".into(),
        rows: vec![
            vec![
                text("cone 06"),
                cell(
                    Value::Number(1234.5),
                    NumFmt::Fixed {
                        decimals: 2,
                        thousands: false,
                    },
                ),
                cell(Value::Number(0.125), NumFmt::Percent { decimals: 2 }),
                date.clone(),
                cell(Value::Bool(true), NumFmt::General),
                cell(
                    Value::Number(1234567.891),
                    NumFmt::Fixed {
                        decimals: 2,
                        thousands: true,
                    },
                ),
            ],
            vec![
                cell(
                    Value::Number(9.5),
                    NumFmt::Currency {
                        symbol: "$".into(),
                        decimals: 2,
                    },
                ),
                cell(Value::DateTime(0.5), NumFmt::Time(TimePattern::Hms)),
                stamp,
                Cell::default(),
                text("tail"),
            ],
        ],
        col_widths: vec![Some(12.5), None, Some(20.0)],
    };
    let second = Sheet {
        name: "Second".into(),
        rows: vec![
            vec![
                text("06"),
                cell(Value::Number(1222.0), NumFmt::General),
                cell(Value::Bool(false), NumFmt::General),
            ],
            vec![
                text("two  spaces"),
                text("line one\nline two"),
                text("a < b & c"),
            ],
        ],
        col_widths: Vec::new(),
    };
    Workbook {
        sheets: vec![first, second],
    }
}

#[test]
fn round_trip_xlsx_ods_csv() {
    let book = sample_book();
    let dir = tempfile::tempdir().unwrap();
    for ext in ["xlsx", "ods"] {
        let out = dir.path().join(format!("book.{ext}"));
        write_book(&book, ext, &out).unwrap();
        let back = read_book(&out, ext).unwrap();
        assert_eq!(back.sheets.len(), 2, "{ext}");
        for (want, got) in book.sheets.iter().zip(&back.sheets) {
            assert_eq!(want.name, got.name, "{ext}");
            assert_eq!(want.rows, got.rows, "{ext} {}", want.name);
            assert_eq!(want.col_widths.len(), got.col_widths.len(), "{ext}");
            for (a, b) in want.col_widths.iter().zip(&got.col_widths) {
                match (a, b) {
                    (Some(a), Some(b)) => assert!((a - b).abs() < 0.3, "{ext}: {a} vs {b}"),
                    (None, None) => {}
                    other => panic!("{ext}: widths {other:?}"),
                }
            }
        }
    }

    let out = dir.path().join("book.csv");
    let files = write_book(&book, "csv", &out).unwrap();
    assert_eq!(
        files,
        vec![
            (dir.path().join("book-1.csv"), "Glaze, one".to_string()),
            (dir.path().join("book-2.csv"), "Second".to_string())
        ]
    );
    let bytes = std::fs::read(&files[0].0).unwrap();
    assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
    // The file holds the cells as shown, with dates in ISO form.
    let shown = String::from_utf8(bytes[3..].to_vec()).unwrap();
    assert_eq!(
        shown.lines().collect::<Vec<_>>(),
        [
            r#"cone 06,1234.50,12.50%,2023-01-01,TRUE,"1,234,567.89""#,
            "$9.50,12:00:00,2023-01-01 18:00:00,,tail"
        ]
    );
    let first = read_book(&files[0].0, "csv").unwrap();
    assert_eq!(first.sheets[0].name, "book-1");
    assert_eq!(first.sheets[0].rows[0][1].value, Value::Number(1234.5));
    assert_eq!(first.sheets[0].rows[0][3].value, Value::DateTime(44927.0));
    let second = read_book(&files[1].0, "csv").unwrap();
    assert_eq!(second.sheets[0].rows[0][0].value, Value::Text("06".into()));
    assert_eq!(second.sheets[0].rows[0][1].value, Value::Number(1222.0));
    assert_eq!(
        second.sheets[0].rows[1][1].value,
        Value::Text("line one\nline two".into())
    );
    assert_eq!(
        second.sheets[0].rows[1][2].value,
        Value::Text("a < b & c".into())
    );

    // A single sheet is written to the file asked for.
    let one = Workbook {
        sheets: vec![book.sheets[1].clone()],
    };
    let single = dir.path().join("single.csv");
    let files = write_book(&one, "csv", &single).unwrap();
    assert_eq!(files, vec![(single.clone(), "Second".to_string())]);
    assert!(single.is_file());
}

#[test]
fn csv_quotes_only_where_needed() {
    let book = Workbook {
        sheets: vec![Sheet {
            name: "q".into(),
            rows: vec![vec![
                text("plain"),
                text("a,b"),
                text("say \"hi\""),
                text("two words"),
            ]],
            col_widths: Vec::new(),
        }],
    };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("q.csv");
    write_book(&book, "csv", &out).unwrap();
    let bytes = std::fs::read(&out).unwrap();
    let body = String::from_utf8(bytes[3..].to_vec()).unwrap();
    assert_eq!(body.trim_end(), r#"plain,"a,b","say ""hi""",two words"#);
}

#[test]
fn empty_sheet_writes_valid_targets() {
    let book = Workbook {
        sheets: vec![
            Sheet {
                name: "Empty".into(),
                ..Default::default()
            },
            Sheet {
                name: "Data".into(),
                rows: vec![vec![text("x")]],
                col_widths: Vec::new(),
            },
        ],
    };
    let dir = tempfile::tempdir().unwrap();
    for ext in ["xlsx", "ods"] {
        let out = dir.path().join(format!("e.{ext}"));
        write_book(&book, ext, &out).unwrap();
        let back = read_book(&out, ext).unwrap();
        assert_eq!(back.sheets.len(), 2, "{ext}");
        assert!(back.sheets[0].rows.is_empty(), "{ext}");
        assert_eq!(back.sheets[1].rows[0][0].value, Value::Text("x".into()));

        let none = dir.path().join(format!("none.{ext}"));
        write_book(&Workbook::default(), ext, &none).unwrap();
        let back = read_book(&none, ext).unwrap();
        assert_eq!(back.sheets.len(), 1, "{ext}");
        assert!(back.sheets[0].rows.is_empty());
    }
    let csv = dir.path().join("e.csv");
    let files = write_book(&book, "csv", &csv).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(std::fs::read(&files[0].0).unwrap(), [0xEF, 0xBB, 0xBF]);
    let zero = dir.path().join("zero.csv");
    assert_eq!(
        write_book(&Workbook::default(), "csv", &zero)
            .unwrap()
            .len(),
        1
    );
    assert!(zero.is_file());
}

#[test]
fn sheet_names_follow_excels_rules() {
    let long = "x".repeat(40);
    let book = Workbook {
        sheets: [
            "a/b:c*d?[e]\\f",
            long.as_str(),
            "Data",
            "data",
            "",
            "'quoted'",
        ]
        .iter()
        .map(|n| Sheet {
            name: n.to_string(),
            rows: vec![vec![text("v")]],
            col_widths: Vec::new(),
        })
        .collect(),
    };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("n.xlsx");
    write_book(&book, "xlsx", &out).unwrap();
    let back = read_book(&out, "xlsx").unwrap();
    assert_eq!(back.sheets.len(), 6);
    let mut seen = std::collections::HashSet::new();
    for s in &back.sheets {
        assert!(
            !s.name.is_empty() && s.name.chars().count() <= 31,
            "{}",
            s.name
        );
        assert!(
            !s.name.contains(['[', ']', ':', '*', '?', '/', '\\']),
            "{}",
            s.name
        );
        assert!(
            !s.name.starts_with('\'') && !s.name.ends_with('\''),
            "{}",
            s.name
        );
        assert!(seen.insert(s.name.to_lowercase()), "duplicate {}", s.name);
    }
}

// ---- hostile and awkward files ----------------------------------------------

#[test]
fn ods_repeat_bomb_is_cheap() {
    let bomb = r#"<table:table table:name="Bomb"><table:table-row table:number-rows-repeated="1048576"><table:table-cell table:number-columns-repeated="16384"/></table:table-row></table:table>"#;
    let start = Instant::now();
    let book = read_bytes(&ods_with(bomb, ""), "ods").unwrap();
    assert!(start.elapsed().as_secs_f32() < 1.0);
    assert!(book.sheets[0].rows.is_empty());

    // A real row first, the repeat after it: the repeat costs nothing.
    let after = r#"<table:table table:name="Bomb"><table:table-row><table:table-cell office:value-type="float" xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" office:value="7"/><table:table-cell table:number-columns-repeated="16384"/></table:table-row><table:table-row table:number-rows-repeated="1048575"><table:table-cell table:number-columns-repeated="16384"/></table:table-row></table:table>"#;
    let book = read_bytes(&ods_with(after, ""), "ods").unwrap();
    assert_eq!(book.sheets[0].rows.len(), 1);
    assert_eq!(book.sheets[0].rows[0].len(), 1);
}

#[test]
fn ods_repeated_cells_and_rows_expand_when_followed_by_data() {
    let t = r#"<table:table table:name="R" xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"><table:table-row table:number-rows-repeated="2"><table:table-cell table:number-columns-repeated="2" office:value-type="string"><text:p>a</text:p></table:table-cell><table:table-cell table:number-columns-repeated="3"/><table:table-cell office:value-type="string"><text:p>z</text:p></table:table-cell></table:table-row><table:table-row table:number-rows-repeated="3"/><table:table-row><table:table-cell office:value-type="float" office:value="1"/></table:table-row></table:table>"#;
    let book = read_bytes(&ods_with(t, ""), "ods").unwrap();
    let rows = shown_rows(&book.sheets[0]);
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[0], ["a", "a", "", "", "", "z"]);
    assert_eq!(rows[1], rows[0]);
    assert!(rows[2..5].iter().all(Vec::is_empty));
    assert_eq!(rows[5], ["1"]);
}

#[test]
fn sheet_cell_cap_is_too_large() {
    let ns = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0""#;
    let wide = format!(
        r#"<table:table table:name="W" {ns}><table:table-row><table:table-cell table:number-columns-repeated="30000000"/><table:table-cell office:value-type="float" office:value="1"/></table:table-row></table:table>"#
    );
    let start = Instant::now();
    assert!(matches!(
        read_bytes(&ods_with(&wide, ""), "ods"),
        Err(Error::TooLarge(_))
    ));
    let tall = format!(
        r#"<table:table table:name="T" {ns}><table:table-row table:number-rows-repeated="1048576"><table:table-cell table:number-columns-repeated="16384" office:value-type="float" office:value="1"/></table:table-row></table:table>"#
    );
    assert!(matches!(
        read_bytes(&ods_with(&tall, ""), "ods"),
        Err(Error::TooLarge(_))
    ));
    // A cell far out costs only the empty cells before it in its row.
    let sparse = xlsx_with(
        "",
        PLAIN_STYLES,
        &sheet_xml(r#"<row r="1048576"><c r="XFD1048576"><v>1</v></c></row>"#),
    );
    let book = read_bytes(&sparse, "xlsx").unwrap();
    assert_eq!(book.sheets[0].rows.len(), 1_048_576);
    assert_eq!(book.sheets[0].rows[1_048_575].len(), 16_384);
    let outside = xlsx_with(
        "",
        PLAIN_STYLES,
        &sheet_xml(r#"<row r="2000000"><c r="A2000000"><v>1</v></c></row>"#),
    );
    assert!(matches!(
        read_bytes(&outside, "xlsx"),
        Err(Error::Damaged(_))
    ));
    assert!(start.elapsed().as_secs_f32() < 5.0);
}

#[test]
fn doctype_is_damaged() {
    let bomb = r#"<!DOCTYPE lolz [<!ENTITY lol "lol"><!ENTITY lol2 "&lol;&lol;&lol;">]>"#;
    let xlsx = xlsx_with(
        "",
        PLAIN_STYLES,
        &format!(
            "{bomb}{}",
            sheet_xml(r#"<row r="1"><c r="A1"><v>1</v></c></row>"#)
        ),
    );
    assert!(matches!(read_bytes(&xlsx, "xlsx"), Err(Error::Damaged(_))));

    let mut zip = Writer::new();
    zip.stored(
        "mimetype",
        b"application/vnd.oasis.opendocument.spreadsheet",
    );
    zip.deflated(
        "content.xml",
        format!("{bomb}{}", ods_content("<table:table table:name=\"x\"/>")).as_bytes(),
    );
    assert!(matches!(
        read_bytes(&zip.finish(), "ods"),
        Err(Error::Damaged(_))
    ));
}

#[test]
fn protected_files_are_protected() {
    let mut ole = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    ole.extend_from_slice(&[0u8; 600]);
    assert!(matches!(read_bytes(&ole, "xlsx"), Err(Error::Protected)));

    let encrypted = ods_with(
        r#"<table:table table:name="x"/>"#,
        r#"<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"><manifest:encryption-data manifest:checksum-type="SHA1/1K" manifest:checksum="AAAA"/></manifest:file-entry>"#,
    );
    assert!(matches!(
        read_bytes(&encrypted, "ods"),
        Err(Error::Protected)
    ));
    assert!(matches!(
        read_bytes(b"not a zip file at all", "xlsx"),
        Err(Error::Damaged(_))
    ));
}

#[test]
fn cancel_is_polled() {
    let mut cells = String::new();
    for _ in 0..9000 {
        cells.push_str(r#"<table:table-cell office:value-type="float" office:value="1"/>"#);
    }
    let t = format!(
        r#"<table:table table:name="C" xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"><table:table-row>{cells}</table:table-row></table:table>"#
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("c.ods");
    std::fs::write(&path, ods_with(&t, "")).unwrap();
    assert!(matches!(
        read_book_with(&path, "ods", &|| true),
        Err(Error::Cancelled)
    ));
    assert!(read_book(&path, "ods").is_ok());

    let csv = dir.path().join("c.csv");
    std::fs::write(&csv, "1,2,3\n".repeat(5000)).unwrap();
    assert!(matches!(
        read_book_with(&csv, "csv", &|| true),
        Err(Error::Cancelled)
    ));
}

// ---- CSV ---------------------------------------------------------------------

#[test]
fn semicolon_csv_with_decimal_comma() {
    let book = read_bytes(b"a;b\n1,5;2", "csv").unwrap();
    let rows = &book.sheets[0].rows;
    assert_eq!(rows[0].len(), 2);
    assert_eq!(rows[1][0].value, Value::Text("1,5".into()));
    assert_eq!(rows[1][1].value, Value::Number(2.0));
}

#[test]
fn csv_delimiters_are_sniffed() {
    for (data, want) in [
        ("a\tb\tc\n1\t2\t3\n", 3),
        ("a|b|c\n1|2|3\n", 3),
        ("a,b\n\"x,y\",2\n", 2),
        ("just one column\nsecond\n", 1),
    ] {
        let book = read_bytes(data.as_bytes(), "csv").unwrap();
        assert_eq!(book.sheets[0].rows[0].len(), want, "{data:?}");
    }
}

#[test]
fn csv_values_are_recognised_in_invariant_form_only() {
    let book = read_bytes(
        b"06,6,0,0.5,-3,1e3,1.,.5,+4,1 000,2026-11-14,2026-13-40,TRUE,00,12345678901234567890\n",
        "csv",
    )
    .unwrap();
    let v: Vec<&Value> = book.sheets[0].rows[0].iter().map(|c| &c.value).collect();
    assert_eq!(v[0], &Value::Text("06".into()));
    assert_eq!(v[1], &Value::Number(6.0));
    assert_eq!(v[2], &Value::Number(0.0));
    assert_eq!(v[3], &Value::Number(0.5));
    assert_eq!(v[4], &Value::Number(-3.0));
    assert_eq!(v[5], &Value::Number(1000.0));
    assert_eq!(v[6], &Value::Text("1.".into()));
    assert_eq!(v[7], &Value::Text(".5".into()));
    assert_eq!(v[8], &Value::Text("+4".into()));
    assert_eq!(v[9], &Value::Text("1 000".into()));
    assert_eq!(v[10], &Value::DateTime(46340.0));
    assert_eq!(v[11], &Value::Text("2026-13-40".into()));
    assert_eq!(v[12], &Value::Text("TRUE".into()));
    assert_eq!(v[13], &Value::Text("00".into()));
    assert!(matches!(v[14], Value::Text(_)));
}

#[test]
fn utf16_csv_with_bom() {
    let mut bytes = vec![0xFF, 0xFE];
    for u in "Cone,Température\n6,1222\n".encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    let book = read_bytes(&bytes, "csv").unwrap();
    assert_eq!(
        book.sheets[0].rows[0][1].value,
        Value::Text("Température".into())
    );
    assert_eq!(book.sheets[0].rows[1][1].value, Value::Number(1222.0));
}

#[test]
fn ragged_and_quoted_csv() {
    let book = read_bytes(b"a,b,c\n1\n\"multi\nline\",\"q\"\"q\"\n", "csv").unwrap();
    let rows = shown_rows(&book.sheets[0]);
    assert_eq!(rows[0].len(), 3);
    assert_eq!(rows[1], ["1"]);
    assert_eq!(rows[2], ["multi\nline", "q\"q"]);
}

// ---- XLSX details --------------------------------------------------------------

#[test]
fn date_1904_system() {
    let xlsx = xlsx_with(
        r#"<workbookPr date1904="1"/>"#,
        PLAIN_STYLES,
        &sheet_xml(
            r#"<row r="1"><c r="A1" s="1"><v>0</v></c><c r="B1" s="1"><v>1</v></c><c r="C1"><v>5</v></c></row>"#,
        ),
    );
    let book = read_bytes(&xlsx, "xlsx").unwrap();
    let row = &book.sheets[0].rows[0];
    assert_eq!(row[0].value, Value::DateTime(1462.0));
    assert_eq!(row[0].shown(), "01/01/1904");
    assert_eq!(row[1].value, Value::DateTime(1463.0));
    assert_eq!(row[2].value, Value::Number(5.0));

    let normal = xlsx_with(
        "",
        PLAIN_STYLES,
        &sheet_xml(r#"<row r="1"><c r="A1" s="1"><v>44927</v></c></row>"#),
    );
    let book = read_bytes(&normal, "xlsx").unwrap();
    assert_eq!(book.sheets[0].rows[0][0].value, Value::DateTime(44927.0));
    assert_eq!(book.sheets[0].rows[0][0].shown(), "01/01/2023");
}

#[test]
fn xlsx_cell_types_and_sparse_cells() {
    let strings = r#"<?xml version="1.0"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>zero</t></si><si><r><t>rich </t></r><r><t>text</t></r><rPh><t>skip</t></rPh></si></sst>"#;
    let mut base = xlsx_with(
        "",
        PLAIN_STYLES,
        &sheet_xml(
            r#"<row r="2"><c r="B2" t="s"><v>1</v></c><c r="D2" t="b"><v>1</v></c><c r="E2" t="e"><v>#DIV/0!</v></c><c r="F2" t="str"><f>A1</f><v>cached</v></c><c r="G2" t="inlineStr"><is><t xml:space="preserve"> in &amp; line </t></is></c><c r="H2"><f>1+1</f><v>2</v></c></row><row r="4"><c r="A4" t="s"><v>0</v></c></row>"#,
        ),
    );
    // Add the shared strings part by rebuilding the package.
    {
        let mut arch = kiln_doc::zipped::Archive::open(&base).unwrap();
        let mut zip = Writer::new();
        for name in arch.names() {
            let data = arch.read(&name).unwrap().unwrap();
            zip.deflated(&name, &data);
        }
        zip.deflated("xl/sharedStrings.xml", strings.as_bytes());
        base = zip.finish();
    }
    let book = read_bytes(&base, "xlsx").unwrap();
    let rows = &book.sheets[0].rows;
    assert_eq!(rows.len(), 4);
    assert!(rows[0].is_empty());
    assert_eq!(rows[1][0].value, Value::Empty);
    assert_eq!(rows[1][1].value, Value::Text("rich text".into()));
    assert_eq!(rows[1][2].value, Value::Empty);
    assert_eq!(rows[1][3].value, Value::Bool(true));
    assert_eq!(rows[1][4].value, Value::Error("#DIV/0!".into()));
    assert_eq!(rows[1][5].value, Value::Text("cached".into()));
    assert_eq!(rows[1][6].value, Value::Text(" in & line ".into()));
    assert_eq!(rows[1][7].value, Value::Number(2.0));
    assert!(rows[2].is_empty());
    assert_eq!(rows[3][0].value, Value::Text("zero".into()));
}

#[test]
fn written_files_are_deterministic() {
    let book = sample_book();
    for ext in ["xlsx", "ods"] {
        assert_eq!(
            sheet::write(&book, ext).unwrap(),
            sheet::write(&book, ext).unwrap(),
            "{ext}"
        );
    }
    let ods = sheet::write(&book, "ods").unwrap();
    let mut zip = kiln_doc::zipped::Archive::open(&ods).unwrap();
    assert_eq!(zip.names()[0], "mimetype");
    assert_eq!(
        zip.read("mimetype").unwrap().unwrap(),
        b"application/vnd.oasis.opendocument.spreadsheet"
    );
}

#[test]
fn repeated_text_is_refused_quickly() {
    let ns = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0""#;
    let text = "t".repeat(10 * 1024);
    let across = format!(
        r#"<table:table table:name="A" {ns}><table:table-row><table:table-cell table:number-columns-repeated="1000000" office:value-type="string"><text:p>{text}</text:p></table:table-cell></table:table-row></table:table>"#
    );
    let down = format!(
        r#"<table:table table:name="D" {ns}><table:table-row table:number-rows-repeated="100000"><table:table-cell office:value-type="string"><text:p>{text}</text:p></table:table-cell></table:table-row></table:table>"#
    );
    let start = Instant::now();
    for table in [across, down] {
        assert!(matches!(
            read_bytes(&ods_with(&table, ""), "ods"),
            Err(Error::TooLarge(_))
        ));
    }
    assert!(start.elapsed().as_secs_f32() < 5.0);
}

#[test]
fn date_1904_moves_dates_and_not_times_of_day() {
    let styles = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="20"/></cellXfs></styleSheet>"#;
    let xlsx = xlsx_with(
        r#"<workbookPr date1904="1"/>"#,
        styles,
        &sheet_xml(r#"<row r="1"><c r="A1" s="1"><v>0.5</v></c></row>"#),
    );
    let book = read_bytes(&xlsx, "xlsx").unwrap();
    assert_eq!(book.sheets[0].rows[0][0].value, Value::DateTime(0.5));
}

#[test]
fn nested_ods_table_does_not_end_the_outer_cell() {
    let ns = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0""#;
    let t = format!(
        r#"<table:table table:name="O" {ns}><table:table-row><table:table-cell office:value-type="string"><text:p>outer</text:p><table:table table:name="in"><table:table-row><table:table-cell office:value-type="string"><text:p>inner</text:p></table:table-cell></table:table-row></table:table></table:table-cell><table:table-cell office:value-type="string"><text:p>next</text:p></table:table-cell></table:table-row></table:table>"#
    );
    let book = read_bytes(&ods_with(&t, ""), "ods").unwrap();
    assert_eq!(book.sheets.len(), 1);
    assert_eq!(shown_rows(&book.sheets[0]), [["outer", "next"]]);
}
