//! Kiln's own document engine, through `Kiln::convert`.

#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;

use lopdf::dictionary;

use kiln_core::{CancelToken, Error, Kiln, Options, Progress};
use kiln_doc::book::{Cell, Sheet, Value};
use kiln_doc::Workbook;
use support::{assert_converted, assert_output, files_in, sample_for, stage};

fn options(dir: &tempfile::TempDir) -> Options {
    Options {
        temp_root: Some(dir.path().join("work")),
        ..Options::default()
    }
}

fn text_cell(text: &str) -> Cell {
    Cell {
        value: Value::Text(text.to_owned()),
        ..Cell::default()
    }
}

fn workbook(names: &[&str]) -> Workbook {
    Workbook {
        sheets: names
            .iter()
            .map(|name| Sheet {
                name: (*name).to_owned(),
                rows: vec![vec![text_cell(name), text_cell("x")]],
                ..Sheet::default()
            })
            .collect(),
    }
}

#[test]
fn markdown_to_docx_and_back() {
    let (dir, input) = stage(&sample_for("md"));
    let kiln = Kiln::new();
    let docx = kiln.convert(&input, "docx", &options(&dir)).unwrap();
    assert_eq!(docx, dir.path().join("sample.docx"));
    assert_output(&docx, "docx");
    let md = kiln.convert(
        &docx,
        "md",
        &Options {
            out_dir: Some(dir.path().join("back")),
            ..options(&dir)
        },
    );
    // The folder doesn't exist yet: Kiln says so rather than making it.
    assert!(matches!(md, Err(Error::OutputDirNotFound(_))), "{md:?}");
    fs::create_dir(dir.path().join("back")).unwrap();
    let md = kiln
        .convert(
            &docx,
            "md",
            &Options {
                out_dir: Some(dir.path().join("back")),
                ..options(&dir)
            },
        )
        .unwrap();
    assert_output(&md, "md");
    assert!(files_in(&dir.path().join("work")).is_empty());
}

#[test]
fn a_document_to_pdf_is_a_pdf() {
    for ext in ["md", "html", "txt", "csv", "epub"] {
        let (dir, input) = stage(&sample_for(ext));
        let out = Kiln::new().convert(&input, "pdf", &options(&dir)).unwrap();
        assert_eq!(fs::read(&out).unwrap()[..5], *b"%PDF-", "{ext}");
        assert!(files_in(&dir.path().join("work")).is_empty(), "{ext}");
    }
}

#[test]
fn a_title_comes_from_the_file_name_when_there_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("Quarterly notes.md");
    fs::write(&input, "Some words.\n").unwrap();
    let out = Kiln::new().convert(&input, "html", &options(&dir)).unwrap();
    let html = fs::read_to_string(out).unwrap();
    assert!(html.contains("<title>Quarterly notes</title>"), "{html}");
    // A title the document has is kept.
    let input = dir.path().join("other.md");
    fs::write(&input, "---\ntitle: Own title\n---\n\nWords.\n").unwrap();
    let out = Kiln::new().convert(&input, "html", &options(&dir)).unwrap();
    let html = fs::read_to_string(out).unwrap();
    assert!(!html.contains("<title>other</title>"), "{html}");
}

#[test]
fn a_workbook_to_csv_is_one_file_or_one_per_sheet() {
    let dir = tempfile::tempdir().unwrap();
    let one = dir.path().join("one.xlsx");
    kiln_doc::write_book(&workbook(&["Only"]), "xlsx", &one).unwrap();
    let out = Kiln::new().convert_outputs(
        &one,
        "csv",
        &options(&dir),
        &mut |_| {},
        &CancelToken::new(),
    );
    assert_eq!(out.unwrap(), [dir.path().join("one.csv")]);

    let many = dir.path().join("many.xlsx");
    kiln_doc::write_book(&workbook(&["North", "South"]), "xlsx", &many).unwrap();
    let out = Kiln::new()
        .convert_outputs(
            &many,
            "csv",
            &options(&dir),
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(
        out,
        [
            dir.path().join("many-North.csv"),
            dir.path().join("many-South.csv")
        ]
    );
    let text = fs::read_to_string(&out[1]).unwrap();
    assert!(text.contains("South,x"), "{text}");
}

#[test]
fn spreadsheets_convert_among_themselves_and_to_html_and_pdf() {
    let kiln = Kiln::new();
    for (from, targets) in [
        ("csv", &["xlsx", "ods", "html", "pdf"][..]),
        ("xlsx", &["ods", "html", "pdf", "csv"][..]),
        ("ods", &["xlsx", "html", "pdf", "csv"][..]),
    ] {
        for target in targets {
            let (dir, input) = stage(&sample_for(from));
            let out = kiln.convert(&input, target, &options(&dir)).unwrap();
            assert_converted(&out, Some(from), target);
        }
    }
}

#[test]
fn every_document_pair_between_kilns_types_converts() {
    let kiln = Kiln::new();
    for from in ["md", "html", "docx", "odt", "epub", "rtf", "txt", "mobi"] {
        for to in ["md", "html", "docx", "odt", "epub", "rtf", "txt", "pdf"] {
            if from == to {
                continue;
            }
            let (dir, input) = stage(&sample_for(from));
            let out = kiln
                .convert(&input, to, &options(&dir))
                .unwrap_or_else(|e| panic!("{from} to {to}: {e}"));
            assert_converted(&out, Some(from), to);
        }
    }
}

#[test]
fn progress_starts_unknown_and_ends_whole() {
    let (dir, input) = stage(&sample_for("md"));
    let mut seen = vec![];
    Kiln::new()
        .convert_with(
            &input,
            "docx",
            &options(&dir),
            &mut |p| seen.push(p),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(seen.first(), Some(&Progress::Indeterminate));
    assert_eq!(seen.last(), Some(&Progress::Fraction(1.0)));
}

#[test]
fn a_cancelled_job_leaves_nothing() {
    let (dir, input) = stage(&sample_for("md"));
    let cancel = CancelToken::new();
    cancel.cancel();
    let err = Kiln::new()
        .convert_with(&input, "pdf", &options(&dir), &mut |_| {}, &cancel)
        .unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err:?}");
    assert!(!dir.path().join("sample.pdf").exists());
    assert!(files_in(&dir.path().join("work")).is_empty());
}

#[test]
fn a_damaged_document_is_a_plain_failure() {
    let dir = tempfile::tempdir().unwrap();
    // A ZIP that is not a DOCX.
    let input = dir.path().join("broken.docx");
    let mut bytes = b"PK\x03\x04".to_vec();
    bytes.extend_from_slice(&[0u8; 64]);
    fs::write(&input, bytes).unwrap();
    let err = Kiln::new()
        .convert(&input, "odt", &options(&dir))
        .unwrap_err();
    assert!(matches!(err, Error::Unreadable { .. }), "{err:?}");
    assert!(
        err.to_string().starts_with("Couldn't read broken.docx: "),
        "{err}"
    );
    assert!(
        !err.to_string().contains(dir.path().to_str().unwrap()),
        "{err}"
    );
}

#[test]
fn an_svg_picture_reaches_the_docx_as_a_png() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("dot.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><circle cx="20" cy="20" r="15" fill="red"/></svg>"#,
    )
    .unwrap();
    let input = dir.path().join("pic.md");
    fs::write(&input, "Text\n\n![a dot](dot.svg)\n").unwrap();
    let out = Kiln::new().convert(&input, "docx", &options(&dir)).unwrap();
    let zip = fs::read(&out).unwrap();
    let has = |needle: &[u8]| zip.windows(needle.len()).any(|w| w == needle);
    assert!(has(b"word/media/"), "the picture is in the file");
    assert!(!has(b".svg"), "no SVG is left in the file");
}

#[test]
fn a_pdfs_bullets_reach_the_docx_as_a_list() {
    // A PDF that LibreOffice made, with a title, a heading, emphasis, a list
    // of three bullets set in the Symbol font, and a table. Kiln keeps its
    // text only, but the bullets are real ones and make a list.
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("trip-plan.pdf");
    fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/trip-plan.pdf"),
        &input,
    )
    .unwrap();
    let docx = Kiln::new().convert(&input, "docx", &options(&dir)).unwrap();
    let doc = kiln_doc::read_document(&docx, "docx", &|| false).unwrap();
    let list = doc
        .blocks
        .iter()
        .find_map(|b| match b {
            kiln_doc::model::Block::List { ordered, items } => Some((ordered.is_none(), items)),
            _ => None,
        })
        .expect("the bullets make a list");
    assert!(list.0, "a bulleted list");
    assert_eq!(list.1.len(), 3);
    let bytes = fs::read(&docx).unwrap();
    let mut zip = kiln_doc::zipped::Archive::open(&bytes).unwrap();
    let xml = String::from_utf8(zip.read("word/document.xml").unwrap().unwrap()).unwrap();
    // No private-use character is left for Word to show as a box.
    assert!(
        !xml.chars().any(|c| ('\u{E000}'..='\u{F8FF}').contains(&c)),
        "a private-use character reached the document"
    );
}

/// The title, heading, emphasis and bullets of `trip-plan.pdf`, read back from
/// the file Kiln made.
fn check_trip_plan_structure(doc: &kiln_doc::Document) {
    use kiln_doc::model::{Block, Inline, Style};
    let headings = |level: u8, want: &str| {
        doc.blocks
            .iter()
            .filter(|b| match b {
                Block::Heading {
                    level: l, content, ..
                } if *l == level => {
                    matches!(&content[..], [Inline::Text { text, .. }] if text == want)
                }
                _ => false,
            })
            .count()
    };
    // The title, and the heading under it at the first level of headings.
    assert_eq!(
        headings(1, "Kiln fixture"),
        2,
        "the title and the heading: {:?}",
        doc.blocks
    );
    let runs: Vec<(String, Style)> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Paragraph { content, .. } => Some(content),
            _ => None,
        })
        .flatten()
        .filter_map(|i| match i {
            Inline::Text { text, style } if !style.is_empty() => Some((text.clone(), *style)),
            _ => None,
        })
        .collect();
    assert!(
        runs.contains(&("emphasis".to_owned(), Style::ITALIC)),
        "an italic run: {runs:?}"
    );
    assert!(
        runs.contains(&("strong text".to_owned(), Style::BOLD)),
        "a bold run: {runs:?}"
    );
    let lists: Vec<usize> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::List {
                ordered: None,
                items,
            } => Some(items.len()),
            _ => None,
        })
        .collect();
    assert_eq!(lists, [3], "one list of three bullets");
    // The table is a table of three rows of two cells.
    let tables: Vec<(usize, usize)> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Table(t) => Some((t.rows.len(), t.rows.iter().map(Vec::len).max().unwrap_or(0))),
            _ => None,
        })
        .collect();
    assert_eq!(tables, [(3, 2)], "{:?}", doc.blocks);
}

#[test]
fn a_pdfs_headings_emphasis_and_list_reach_the_docx_odt_and_rtf() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("trip-plan.pdf");
    fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/trip-plan.pdf"),
        &input,
    )
    .unwrap();
    for to in ["docx", "odt", "rtf"] {
        let out = Kiln::new().convert(&input, to, &options(&dir)).unwrap();
        let doc = kiln_doc::read_document(&out, to, &|| false).unwrap();
        check_trip_plan_structure(&doc);
    }
}

#[test]
fn a_pdf_that_cannot_be_read_by_its_layout_is_still_converted_as_text() {
    // Rotated text has no lines to read: the result is the text-only one,
    // a paragraph for each line, with no heading made from it.
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("rotated.pdf");
    let content = b"BT /F1 12 Tf 0 1 -1 0 300 100 Tm (First line of rotated words) Tj \
        0 1 -1 0 316 100 Tm (Second line of rotated words) Tj ET";
    let mut doc = lopdf::Document::with_version("1.5");
    let pages = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica"
    });
    let stream = doc.add_object(lopdf::Stream::new(dictionary! {}, content.to_vec()));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => stream,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! {"Font" => dictionary! {"F1" => font}},
    });
    doc.objects.insert(
        pages,
        lopdf::Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1
        }),
    );
    let catalog = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages});
    doc.trailer.set("Root", catalog);
    doc.save(&input).unwrap();
    let out = Kiln::new().convert(&input, "docx", &options(&dir)).unwrap();
    let read = kiln_doc::read_document(&out, "docx", &|| false).unwrap();
    assert!(
        read.blocks
            .iter()
            .all(|b| matches!(b, kiln_doc::model::Block::Paragraph { .. })),
        "{:?}",
        read.blocks
    );
    assert!(!read.blocks.is_empty());
}
