//! Number formats, the table document and LibreOffice.

use std::path::{Path, PathBuf};
use std::time::Instant;

use super::{cell, text};
use kiln_doc::book::{Cell, DatePattern, NumFmt, Sheet, TimePattern, Value, Workbook};
use kiln_doc::model::{Align, Block, Inline};
use kiln_doc::{book_as_document, write_book};

// ---- number formats ----------------------------------------------------------------

#[test]
fn number_format_codes() {
    use NumFmt::*;
    let fixed = |decimals, thousands| Fixed {
        decimals,
        thousands,
    };
    for (code, want) in [
        ("General", General),
        ("@", Text),
        ("0", fixed(0, false)),
        ("0.00", fixed(2, false)),
        ("#,##0", fixed(0, true)),
        ("#,##0.00_);(#,##0.00)", fixed(2, true)),
        ("[Red]0.0", fixed(1, false)),
        ("0.0%", Percent { decimals: 1 }),
        (
            "[$€-407] #,##0.00",
            Currency {
                symbol: "€".into(),
                decimals: 2,
            },
        ),
        (
            "$#,##0",
            Currency {
                symbol: "$".into(),
                decimals: 0,
            },
        ),
        ("yyyy-mm-dd", Date(DatePattern::Iso)),
        ("dd/mm/yyyy", Date(DatePattern::Dmy)),
        ("m/d/yy", Date(DatePattern::Mdy)),
        ("d-mmm-yy", Date(DatePattern::DMonY)),
        ("d mmmm yyyy", Date(DatePattern::Long)),
        ("mmm-yy", Date(DatePattern::MonthYear)),
        ("h:mm", Time(TimePattern::Hm)),
        ("h:mm:ss", Time(TimePattern::Hms)),
        ("h:mm AM/PM", Time(TimePattern::HmAmPm)),
        ("[h]:mm:ss", Time(TimePattern::Hms)),
        ("mm:ss", Time(TimePattern::Hms)),
        (
            "yyyy-mm-dd h:mm",
            DateTime(DatePattern::Iso, TimePattern::Hm),
        ),
        (
            "d/m/yyyy \"at\" h:mm:ss",
            DateTime(DatePattern::Dmy, TimePattern::Hms),
        ),
        // Quoted text, escapes and brackets hide their letters.
        ("0 \"days\"", fixed(0, false)),
        ("0\\d", fixed(0, false)),
        ("[Color10]0", fixed(0, false)),
        ("0.00E+00", General),
        ("# ?/?", General),
    ] {
        assert_eq!(NumFmt::from_code(code), want, "{code}");
    }
    for (id, want) in [
        (0, Some(General)),
        (1, Some(fixed(0, false))),
        (2, Some(fixed(2, false))),
        (3, Some(fixed(0, true))),
        (4, Some(fixed(2, true))),
        (9, Some(Percent { decimals: 0 })),
        (10, Some(Percent { decimals: 2 })),
        (14, Some(Date(DatePattern::Mdy))),
        (15, Some(Date(DatePattern::DMonY))),
        (17, Some(Date(DatePattern::MonthYear))),
        (18, Some(Time(TimePattern::HmAmPm))),
        (19, Some(Time(TimePattern::HmsAmPm))),
        (20, Some(Time(TimePattern::Hm))),
        (21, Some(Time(TimePattern::Hms))),
        (22, Some(DateTime(DatePattern::Mdy, TimePattern::Hm))),
        (45, Some(Time(TimePattern::Hms))),
        (46, Some(Time(TimePattern::Hms))),
        (47, Some(Time(TimePattern::Hms))),
        (49, Some(Text)),
        (164, None),
    ] {
        assert_eq!(NumFmt::from_id(id), want, "id {id}");
    }
}

#[test]
fn cells_are_shown_as_formatted() {
    let n = |v, f| cell(Value::Number(v), f).shown();
    assert_eq!(n(1222.0, NumFmt::General), "1222");
    assert_eq!(n(0.1 + 0.2, NumFmt::General), "0.3");
    assert_eq!(n(-0.0, NumFmt::General), "0");
    assert_eq!(n(1.5, NumFmt::General), "1.5");
    assert_eq!(
        n(
            -1234.567,
            NumFmt::Fixed {
                decimals: 1,
                thousands: true
            }
        ),
        "-1,234.6"
    );
    assert_eq!(
        n(
            -0.001,
            NumFmt::Fixed {
                decimals: 1,
                thousands: false
            }
        ),
        "0.0"
    );
    assert_eq!(n(0.256, NumFmt::Percent { decimals: 1 }), "25.6%");
    assert_eq!(
        n(
            12.5,
            NumFmt::Currency {
                symbol: "€".into(),
                decimals: 2
            }
        ),
        "€12.50"
    );
    let d = |v, f| cell(Value::DateTime(v), f).shown();
    assert_eq!(d(44927.0, NumFmt::Date(DatePattern::Dmy)), "01/01/2023");
    assert_eq!(d(44927.0, NumFmt::Date(DatePattern::DMonY)), "1-Jan-23");
    assert_eq!(
        d(44927.0, NumFmt::Date(DatePattern::Long)),
        "1 January 2023"
    );
    assert_eq!(d(44927.0, NumFmt::Date(DatePattern::MonthYear)), "Jan-23");
    assert_eq!(d(61.0, NumFmt::Date(DatePattern::Iso)), "1900-03-01");
    assert_eq!(d(1.0, NumFmt::Date(DatePattern::Iso)), "1900-01-01");
    assert_eq!(d(0.75, NumFmt::Time(TimePattern::HmAmPm)), "6:00 PM");
    assert_eq!(d(0.0, NumFmt::Time(TimePattern::HmAmPm)), "12:00 AM");
    assert_eq!(d(0.999999, NumFmt::Time(TimePattern::Hms)), "00:00:00");
    assert_eq!(d(44927.0, NumFmt::General), "2023-01-01");
    assert_eq!(d(44927.5, NumFmt::General), "2023-01-01 12:00:00");
    assert_eq!(cell(Value::Bool(false), NumFmt::General).shown(), "FALSE");
    assert_eq!(
        cell(Value::Error("#N/A".into()), NumFmt::General).shown(),
        "#N/A"
    );
    assert_eq!(Cell::default().shown(), "");
}

// ---- the table document -----------------------------------------------------------------

#[test]
fn table_document_has_heading_per_sheet() {
    let book = Workbook {
        sheets: vec![
            Sheet {
                name: "Alpha".into(),
                rows: vec![
                    vec![text("Name"), text("Qty")],
                    vec![text("pot"), cell(Value::Number(4.0), NumFmt::General)],
                    vec![text("ragged")],
                ],
                col_widths: Vec::new(),
            },
            Sheet {
                name: "Beta".into(),
                rows: vec![vec![text("only")]],
                col_widths: Vec::new(),
            },
            Sheet {
                name: "Blank".into(),
                ..Default::default()
            },
        ],
    };
    let doc = book_as_document(&book).unwrap();
    let kinds: Vec<&str> = doc
        .blocks
        .iter()
        .map(|b| match b {
            Block::Heading { level: 2, .. } => "h2",
            Block::Table(_) => "table",
            Block::PageBreak => "break",
            _ => "other",
        })
        .collect();
    assert_eq!(
        kinds,
        ["h2", "table", "break", "h2", "table", "break", "h2"]
    );
    let Block::Heading { content, .. } = &doc.blocks[0] else {
        panic!()
    };
    assert!(matches!(&content[0], Inline::Text { text, .. } if text == "Alpha"));
    let Block::Table(t) = &doc.blocks[1] else {
        panic!()
    };
    assert_eq!(t.head_rows, 1);
    assert_eq!(t.rows.len(), 3);
    assert!(t.rows.iter().all(|r| r.len() == 2));
    assert_eq!(t.rows[1][1].align, Align::Right);
    assert_eq!(t.rows[1][0].align, Align::Left);
    assert_eq!(kiln_doc::sheet::table::column_count(t), 2);
    let html = kiln_doc::write::write(&doc, "html").unwrap();
    let html = String::from_utf8(html).unwrap();
    assert!(html.contains("<h2>Alpha</h2>") || html.contains(">Alpha</h2>"));
    assert!(html.contains("<thead>"));
}

// ---- LibreOffice -------------------------------------------------------------------------------

fn soffice() -> Option<PathBuf> {
    let path = PathBuf::from(r"C:\Program Files\LibreOffice\program\soffice.com");
    path.is_file().then_some(path)
}

fn libreoffice_csv(soffice: &Path, dir: &Path, input: &Path) -> String {
    use std::process::{Command, Stdio};
    use std::time::Duration;
    let out_dir = dir.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let profile = dir.join("profile").to_string_lossy().replace('\\', "/");
    let mut cmd = Command::new(soffice);
    cmd.args(["--headless", "--norestore", "--nologo"])
        .arg(format!("-env:UserInstallation=file:///{profile}"))
        .args(["--convert-to", "csv", "--outdir"])
        .arg(&out_dir)
        .arg(input)
        .env("SAL_DISABLE_DEFAULTPRINTER", "1")
        .env("SAL_DISABLE_PRINTERLIST", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > Duration::from_secs(180) {
            let _ = child.kill();
            panic!("LibreOffice did not finish converting {}", input.display());
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    assert!(status.success(), "LibreOffice failed: {status}");
    let stem = input.file_stem().unwrap().to_string_lossy().into_owned();
    // LibreOffice may name the file after the sheet as well as the input.
    let mut found = String::new();
    for entry in std::fs::read_dir(&out_dir).unwrap() {
        let path = entry.unwrap().path();
        if path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(&stem)
        {
            found.push_str(&String::from_utf8_lossy(&std::fs::read(path).unwrap()));
        }
    }
    found
}

#[test]
fn written_workbooks_open_in_libreoffice() {
    let Some(soffice) = soffice() else {
        eprintln!("skipped: LibreOffice was not found");
        return;
    };
    let book = Workbook {
        sheets: vec![Sheet {
            name: "Kiln".into(),
            rows: vec![
                vec![text("Cone"), text("Temperature")],
                vec![text("6"), cell(Value::Number(1222.0), NumFmt::General)],
            ],
            col_widths: vec![Some(10.0)],
        }],
    };
    let dir = tempfile::tempdir().unwrap();
    for ext in ["xlsx", "ods"] {
        let out = dir.path().join(format!("lo_{ext}.{ext}"));
        write_book(&book, ext, &out).unwrap();
        let csv = libreoffice_csv(&soffice, dir.path(), &out);
        assert!(csv.contains("1222"), "{ext}: {csv:?}");
    }
}

#[test]
fn table_document_refuses_what_padding_would_blow_up() {
    // 100,000 one-cell rows and one row of 16,384 cells are 100,001 cells,
    // but padded to a rectangle they are 1.6 billion.
    let mut rows: Vec<Vec<Cell>> = (0..100_000).map(|_| vec![text("x")]).collect();
    rows.push(vec![text("y"); 16_384]);
    let book = Workbook {
        sheets: vec![Sheet {
            name: "Wide".into(),
            rows,
            col_widths: Vec::new(),
        }],
    };
    assert!(book.cell_count() < 200_000);
    assert!(matches!(
        book_as_document(&book),
        Err(kiln_doc::Error::TooLarge(_))
    ));
}
