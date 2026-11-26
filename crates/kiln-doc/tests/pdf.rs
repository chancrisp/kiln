//! Tests of the PDF writer.

mod common;

use std::path::PathBuf;

use common::{everything, para, text, tiny_png};
use kiln_doc::book::{Cell as SheetCell, Sheet, Value, Workbook};
use kiln_doc::model::{Align, Block, Cell, Document, Inline, MediaId, PageSetup, Style, Table};
use kiln_doc::read::read;
use kiln_doc::{book_as_document, limits, pdf, Error};

fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn no_cancel() -> bool {
    false
}

fn make(doc: &Document) -> Vec<u8> {
    pdf::to_pdf(doc, &no_cancel).expect("the PDF is written")
}

fn extract(bytes: &[u8]) -> String {
    pdf_extract::extract_text_from_mem(bytes).expect("the PDF's text is read")
}

/// The text with every run of white space made one space.
fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn page_sizes(bytes: &[u8]) -> Vec<(f32, f32)> {
    let doc = lopdf::Document::load_mem(bytes).expect("lopdf reads the PDF");
    doc.get_pages()
        .values()
        .map(|id| {
            let page = doc.get_dictionary(*id).unwrap();
            let b = page.get(b"MediaBox").unwrap().as_array().unwrap();
            let n = |i: usize| b[i].as_float().unwrap();
            (n(2) - n(0), n(3) - n(1))
        })
        .collect()
}

fn doc_of(blocks: Vec<Block>) -> Document {
    Document {
        blocks,
        ..Default::default()
    }
}

#[test]
fn fixture_md_to_pdf_has_text() {
    let doc = read(&fixture("sample.md"), "md", None, &no_cancel).unwrap();
    let bytes = make(&doc);
    assert!(bytes.starts_with(b"%PDF-"));
    assert!(!page_sizes(&bytes).is_empty());
    let text = extract(&bytes);
    assert!(text.contains("Kiln fixture"), "{text}");
    assert!(text.contains("glaze"), "{text}");
}

#[test]
fn markup_never_injects() {
    let hostile = [
        "#import \"@preview/x:0.1.0\": *",
        "] #panic() [",
        "say \"hi\" and \\ then \\\" and \\n",
        "$x$ and $ x^2 $",
        "= not a heading",
        "- not a list",
        "// not a comment /* nor this */",
        "<label> @ref #let x = 1",
        "ctl\u{1}\u{2}\u{7}chars\u{1b}here",
        "```raw``` `tick`",
    ];
    let blocks: Vec<Block> = hostile.iter().map(|s| para(s)).collect();
    let mut doc = doc_of(blocks);
    doc.meta.title = Some("#panic() \"title\" ]".to_string());
    doc.meta.authors = vec!["\\ \" #x".to_string()];
    let bytes = make(&doc);
    let got = squash(&extract(&bytes));
    for s in hostile {
        let visible: String = s.chars().filter(|c| !c.is_control()).collect();
        assert!(
            got.contains(&squash(&visible)),
            "{visible:?} is missing from {got:?}"
        );
    }
}

#[test]
fn hostile_strings_in_every_position_compile() {
    let nasty = "#import \"@preview/x:0.1.0\"] [ \" \\ $ ` * _ < > @ \u{0}\u{1}";
    let t = |s: &str| text(s);
    let table = Table {
        look: None,
        caption: vec![t(nasty)],
        head_rows: 1,
        rows: vec![
            vec![Cell {
                blocks: vec![para(nasty)],
                ..Default::default()
            }],
            vec![Cell {
                blocks: vec![para(nasty)],
                ..Default::default()
            }],
        ],
        widths: Vec::new(),
    };
    let doc = doc_of(vec![
        Block::Heading {
            level: 2,
            content: vec![t(nasty)],
            id: Some(nasty.to_string()),
        },
        Block::Paragraph {
            content: vec![
                Inline::Link {
                    href: nasty.to_string(),
                    content: vec![t(nasty)],
                },
                Inline::Link {
                    href: format!("#{nasty}"),
                    content: vec![t(nasty)],
                },
                Inline::Anchor(nasty.to_string()),
                Inline::Image {
                    media: MediaId(7),
                    alt: nasty.to_string(),
                    width_pt: Some(f32::NAN),
                    height_pt: Some(-3.0),
                },
                Inline::Note(vec![para(nasty)]),
            ],
            align: Align::Center,
        },
        Block::Code {
            text: nasty.to_string(),
            lang: Some(nasty.to_string()),
        },
        Block::Quote(vec![para(nasty)]),
        Block::List {
            ordered: None,
            items: vec![vec![para(nasty)]],
        },
        Block::Table(table),
    ]);
    make(&doc);
}

#[test]
fn scripts_round_trip() {
    let doc = doc_of(vec![para("مرحبا"), para("漢字かな"), para("Привет мир")]);
    let bytes = make(&doc);
    let got = squash(&extract(&bytes));
    // Each of these scripts has a font in every Windows install. A PDF
    // keeps the glyphs of a right-to-left run in the order that they are
    // drawn, so the extractor gives that run back reversed, and it puts a
    // space where the font changes.
    let no_space = |s: &str| s.split_whitespace().collect::<String>();
    let reversed: String = "مرحبا".chars().rev().collect();
    assert!(
        got.contains("مرحبا") || got.contains(&reversed),
        "the Arabic word is missing from {got:?}"
    );
    assert!(no_space(&got).contains("漢字かな"), "{got:?}");
    assert!(got.contains("Привет мир"), "{got:?}");
}

fn wide_book(columns: usize, rows: usize) -> Workbook {
    let cell = |s: String| SheetCell {
        value: Value::Text(s),
        ..Default::default()
    };
    let mut sheet = Sheet {
        name: "Wide".to_string(),
        ..Default::default()
    };
    sheet
        .rows
        .push((0..columns).map(|c| cell(format!("col{c:02}"))).collect());
    for r in 1..rows {
        sheet
            .rows
            .push((0..columns).map(|c| cell(format!("r{r}c{c}"))).collect());
    }
    Workbook {
        sheets: vec![sheet],
    }
}

#[test]
fn wide_sheet_is_landscape_and_banded() {
    let doc = book_as_document(&wide_book(45, 3)).unwrap();
    let bytes = make(&doc);
    let pages = page_sizes(&bytes);
    assert!(!pages.is_empty());
    for (w, h) in &pages {
        assert!(w > h, "{w} x {h} is not landscape");
    }
    let got = extract(&bytes);
    // Column 1 is repeated on each band, and every column is somewhere.
    assert_eq!(got.matches("col00").count(), 3, "{got}");
    for c in 0..45 {
        assert!(got.contains(&format!("col{c:02}")), "col{c:02}");
    }
    assert!(got.contains("r2c44"));
}

#[test]
fn narrow_sheet_stays_portrait() {
    let doc = book_as_document(&wide_book(5, 3)).unwrap();
    let pages = page_sizes(&make(&doc));
    assert!(pages.iter().all(|(w, h)| w < h), "{pages:?}");
}

#[test]
fn sheets_start_on_their_own_pages() {
    let mut book = wide_book(3, 2);
    let mut second = book.sheets[0].clone();
    second.name = "Second".to_string();
    book.sheets.push(second);
    let bytes = make(&book_as_document(&book).unwrap());
    assert_eq!(page_sizes(&bytes).len(), 2);
}

#[test]
fn pdf_cell_cap_is_too_large() {
    let row: Vec<Cell> = vec![Cell::default(); 1000];
    let rows = vec![row; limits::MAX_PDF_CELLS as usize / 1000 + 1];
    let doc = doc_of(vec![Block::Table(Table {
        rows,
        head_rows: 1,
        ..Default::default()
    })]);
    match pdf::to_pdf(&doc, &no_cancel) {
        Err(Error::TooLarge(_)) => {}
        other => panic!("expected TooLarge, got {:?}", other.map(|b| b.len())),
    }
}

#[test]
fn package_import_is_refused() {
    let doc = Document::default();
    let source = "#import \"@preview/example:0.1.0\": *\nhello";
    match pdf::compile_source(source, &doc, &no_cancel) {
        Err(Error::Damaged(_)) => {}
        other => panic!("expected Damaged, got {:?}", other.map(|b| b.len())),
    }
}

#[test]
fn files_outside_the_media_are_refused() {
    let doc = Document::default();
    for source in [
        "#read(\"/etc/hosts\")",
        "#read(\"C:/Windows/win.ini\")",
        "#include \"other.typ\"",
        "#image(\"/media/99.png\")",
        "#read(\"../secret\")",
    ] {
        assert!(
            matches!(
                pdf::compile_source(source, &doc, &no_cancel),
                Err(Error::Damaged(_))
            ),
            "{source}"
        );
    }
}

#[test]
fn output_is_deterministic() {
    let doc = everything();
    let a = make(&doc);
    let b = make(&doc);
    assert!(a == b, "two runs gave different bytes");
}

#[test]
fn everything_makes_a_pdf_with_its_words() {
    let doc = everything();
    let bytes = make(&doc);
    let got = squash(&extract(&bytes));
    assert!(got.contains("Everything"), "{got}");
    assert!(got.contains("Plain,"), "{got}");
    let info = lopdf::Document::load_mem(&bytes).unwrap();
    assert!(!info.get_pages().is_empty());
    assert!(image_count(&info) >= 1, "the picture was left out");
}

fn image_count(pdf: &lopdf::Document) -> usize {
    pdf.objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| {
            s.dict
                .get(b"Subtype")
                .and_then(|v| v.as_name())
                .is_ok_and(|n| n == b"Image")
        })
        .count()
}

#[test]
fn an_empty_document_is_one_blank_page() {
    let bytes = make(&Document::default());
    assert_eq!(page_sizes(&bytes).len(), 1);
}

#[test]
fn fuzzed_strings_compile() {
    let alphabet: Vec<char> =
        "#[]()\"\\$*_`<>@=-+/~{};:.,|&%^! \t\n\u{1}\u{7f}\u{85}e\u{e9}\u{6f22}\u{645}\u{202e}\u{200f}0"
            .chars()
            .collect();
    let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for round in 0..3 {
        let mut strings = Vec::new();
        for _ in 0..120 {
            let len = (next() % 40) as usize;
            strings.push(
                (0..len)
                    .map(|_| alphabet[(next() % alphabet.len() as u64) as usize])
                    .collect::<String>(),
            );
        }
        let mut blocks = Vec::new();
        let mut cells = Vec::new();
        for (n, s) in strings.iter().enumerate() {
            match n % 6 {
                0 => blocks.push(para(s)),
                1 => blocks.push(Block::Heading {
                    level: (n % 7) as u8,
                    content: vec![text(s)],
                    id: Some(s.clone()),
                }),
                2 => blocks.push(Block::Code {
                    text: s.clone(),
                    lang: Some(s.clone()),
                }),
                3 => blocks.push(Block::Paragraph {
                    content: vec![
                        Inline::Link {
                            href: s.clone(),
                            content: vec![text(s)],
                        },
                        Inline::Link {
                            href: format!("#{s}"),
                            content: vec![text(s)],
                        },
                        Inline::Anchor(s.clone()),
                        Inline::Note(vec![para(s)]),
                    ],
                    align: Align::Right,
                }),
                4 => blocks.push(Block::Quote(vec![para(s)])),
                _ => cells.push(Cell {
                    blocks: vec![para(s)],
                    ..Default::default()
                }),
            }
        }
        blocks.push(Block::Table(Table {
            head_rows: 1,
            rows: cells.chunks(4).map(<[Cell]>::to_vec).collect(),
            ..Default::default()
        }));
        let mut doc = doc_of(blocks);
        doc.meta.title = Some(strings[round].clone());
        doc.meta.authors = vec![strings[round + 1].clone()];
        doc.meta.language = Some(strings[round + 2].clone());
        make(&doc);
    }
}

#[test]
fn a_title_shows_unless_the_first_block_is_that_heading() {
    let mut doc = doc_of(vec![para("body text")]);
    doc.meta.title = Some("Zebra title".to_string());
    assert!(extract(&make(&doc)).contains("Zebra title"));

    let mut doc = doc_of(vec![Block::Heading {
        level: 1,
        content: vec![text("Zebra title")],
        id: None,
    }]);
    doc.meta.title = Some("Zebra title".to_string());
    assert_eq!(extract(&make(&doc)).matches("Zebra title").count(), 1);
}

#[test]
fn page_setup_sets_the_page_size() {
    let mut doc = doc_of(vec![para("x")]);
    doc.page = Some(PageSetup {
        width_pt: 300.0,
        height_pt: 400.0,
        margins_pt: [20.0; 4],
    });
    let sizes = page_sizes(&make(&doc));
    assert!((sizes[0].0 - 300.0).abs() < 0.5 && (sizes[0].1 - 400.0).abs() < 0.5);
    // A page that makes no sense gives the locale's page.
    doc.page = Some(PageSetup {
        width_pt: f32::NAN,
        height_pt: -1.0,
        margins_pt: [1e9; 4],
    });
    let sizes = page_sizes(&make(&doc));
    assert!(sizes[0].0 > 500.0 && sizes[0].1 > 700.0);
}

#[test]
fn pictures_and_links_are_laid_out() {
    let mut doc = doc_of(Vec::new());
    let png = doc.media.add("image/png", tiny_png(), "a.png");
    let svg = doc.media.add(
        "image/svg+xml",
        b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(),
        "a.svg",
    );
    let broken = doc
        .media
        .add("image/png", b"not a picture".to_vec(), "b.png");
    doc.blocks.push(Block::Heading {
        level: 1,
        content: vec![text("Target")],
        id: Some("target".to_string()),
    });
    let image = |media, alt: &str, width_pt| Inline::Image {
        media,
        alt: alt.to_string(),
        width_pt,
        height_pt: None,
    };
    let link = |href: &str, label: &str| Inline::Link {
        href: href.to_string(),
        content: vec![text(label)],
    };
    doc.blocks.push(Block::Paragraph {
        content: vec![
            image(png, "red", Some(5000.0)),
            image(svg, "vector alt", None),
            image(broken, "broken alt", None),
            link("#target", "jump"),
            link("#nowhere", "dead"),
            link("javascript:alert(1)", "script"),
            link("https://example.com/a", "web"),
        ],
        align: Align::Left,
    });
    let bytes = make(&doc);
    let got = squash(&extract(&bytes));
    for w in ["vector alt", "broken alt", "jump", "dead", "script", "web"] {
        assert!(got.contains(w), "{w} is missing from {got:?}");
    }
    // Only the web link is an outside link.
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let uris: Vec<String> = pdf
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .filter_map(|d| d.get(b"A").ok())
        .filter_map(|a| a.as_dict().ok())
        .filter_map(|a| a.get(b"URI").ok())
        .filter_map(|u| u.as_str().ok())
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .collect();
    assert_eq!(uris, vec!["https://example.com/a".to_string()]);
    // The picture is in the file, and the link to the heading goes to it.
    let images = pdf
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| {
            s.dict
                .get(b"Subtype")
                .and_then(|v| v.as_name())
                .is_ok_and(|n| n == b"Image")
        })
        .count();
    assert!(images >= 1, "no picture in the file");
    let jumps = pdf
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .filter(|d| {
            d.get(b"Subtype")
                .and_then(|v| v.as_name())
                .is_ok_and(|n| n == b"Link")
        })
        .filter(|d| {
            d.has(b"Dest")
                || d.get(b"A")
                    .and_then(|a| a.as_dict())
                    .is_ok_and(|a| a.has(b"D"))
        })
        .count();
    assert_eq!(jumps, 1, "the link to the heading is missing");
}

#[test]
fn spans_and_ragged_rows_compile() {
    let cell = |s: &str, cs: u32, rs: u32| Cell {
        blocks: vec![para(s)],
        col_span: cs,
        row_span: rs,
        align: Align::Right,
    };
    let table = Table {
        head_rows: 2,
        rows: vec![
            vec![cell("A", 2, 1), cell("B", 1, 3)],
            vec![cell("C", 1, 9), cell("D", 1, 1)],
            vec![cell("E", 7, 1)],
            vec![cell("F", 1, 1)],
        ],
        ..Default::default()
    };
    let bytes = make(&doc_of(vec![Block::Table(table)]));
    let got = squash(&extract(&bytes));
    for w in ["A", "B", "C", "D", "E", "F"] {
        assert!(got.contains(w), "{w} in {got:?}");
    }
}

#[test]
fn cancel_stops_before_compiling() {
    let doc = doc_of(vec![para("x")]);
    assert!(matches!(pdf::to_pdf(&doc, &|| true), Err(Error::Cancelled)));
}

#[test]
fn styles_lists_and_code_compile() {
    let mut inlines = Vec::new();
    for (i, s) in [
        Style::BOLD | Style::ITALIC,
        Style::UNDERLINE | Style::STRIKE,
        Style::SUP,
        Style::SUB,
        Style::CODE,
        Style::SMALLCAPS,
    ]
    .into_iter()
    .enumerate()
    {
        inlines.push(common::styled(&format!("run{i} "), s));
    }
    let doc = doc_of(vec![
        Block::Paragraph {
            content: inlines,
            align: Align::Justify,
        },
        Block::List {
            ordered: Some(kiln_doc::model::Ordered {
                start: 4,
                style: kiln_doc::model::NumStyle::UpperRoman,
            }),
            items: vec![vec![para("first")], vec![para("second")]],
        },
        Block::Code {
            text: "fn main() {\n\tprintln!(\"hi\");\n}\n".to_string(),
            lang: Some("rust".to_string()),
        },
        Block::Rule,
        Block::PageBreak,
        para("after the break"),
    ]);
    let bytes = make(&doc);
    assert_eq!(page_sizes(&bytes).len(), 2);
    let got = squash(&extract(&bytes));
    assert!(got.contains("run3") && got.contains("println"), "{got}");
}

#[test]
fn to_pdf_file_writes_and_leaves_nothing_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.pdf");
    let doc = doc_of(vec![para("hello file")]);
    kiln_doc::to_pdf(&doc, &out, &no_cancel).unwrap();
    assert!(std::fs::read(&out).unwrap().starts_with(b"%PDF-"));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

    // Cancelled: nothing is made, and nothing that was there is touched.
    let other = dir.path().join("other.pdf");
    assert!(matches!(
        kiln_doc::to_pdf(&doc, &other, &|| true),
        Err(Error::Cancelled)
    ));
    assert!(!other.exists());
    let before = std::fs::read(&out).unwrap();
    assert!(matches!(
        kiln_doc::to_pdf(&doc, &out, &|| true),
        Err(Error::Cancelled)
    ));
    assert_eq!(std::fs::read(&out).unwrap(), before);

    // Failed: too many cells.
    let big = doc_of(vec![Block::Table(Table {
        rows: vec![vec![Cell::default(); 1000]; limits::MAX_PDF_CELLS as usize / 1000 + 1],
        ..Default::default()
    })]);
    let failed = dir.path().join("failed.pdf");
    assert!(matches!(
        kiln_doc::to_pdf(&big, &failed, &no_cancel),
        Err(Error::TooLarge(_))
    ));
    assert!(!failed.exists());
    assert!(!dir.path().join("failed.pdf.kiln-part").exists());

    // The folder is missing: an error, and nothing is left.
    let nowhere = dir.path().join("no/such/folder/out.pdf");
    assert!(matches!(
        kiln_doc::to_pdf(&doc, &nowhere, &no_cancel),
        Err(Error::Io(_))
    ));
}

#[test]
fn cancel_before_the_file_is_written() {
    // The first read is before the layout and the second is before writing.
    let reads = std::cell::Cell::new(0);
    let cancel = || {
        reads.set(reads.get() + 1);
        reads.get() >= 2
    };
    let doc = doc_of(vec![para("x")]);
    assert!(matches!(pdf::to_pdf(&doc, &cancel), Err(Error::Cancelled)));
    assert_eq!(reads.get(), 2);
}

#[test]
fn spans_that_widen_the_grid_count_against_the_cap() {
    // Row k holds one cell that sits to the right of the k spans before it,
    // so the rows hold few cells, but the grid is as wide as it is tall.
    let n = (limits::MAX_PDF_CELLS as f64).sqrt() as usize + 50;
    let rows: Vec<Vec<Cell>> = (0..n)
        .map(|k| {
            vec![Cell {
                blocks: vec![para("x")],
                row_span: (n - k) as u32,
                ..Default::default()
            }]
        })
        .collect();
    let doc = doc_of(vec![Block::Table(Table {
        rows,
        ..Default::default()
    })]);
    assert!(matches!(
        pdf::to_pdf(&doc, &no_cancel),
        Err(Error::TooLarge(_))
    ));
}

fn pdf_links(bytes: &[u8]) -> Vec<String> {
    let pdf = lopdf::Document::load_mem(bytes).unwrap();
    pdf.objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .filter_map(|d| d.get(b"A").ok())
        .filter_map(|a| a.as_dict().ok())
        .filter_map(|a| a.get(b"URI").ok())
        .filter_map(|u| u.as_str().ok())
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .collect()
}

#[test]
fn link_targets_with_spaces_and_non_ascii_are_encoded() {
    let link = |href: &str, label: &str| Inline::Link {
        href: href.to_string(),
        content: vec![text(label)],
    };
    let doc = doc_of(vec![Block::Paragraph {
        content: vec![
            link("https://example.com/a b/c", "spaced"),
            link("https://example.com/caf\u{e9}/\u{6f22}", "accented"),
            link("mailto:j\u{fc}rgen@example.com", "mail"),
        ],
        align: Align::Left,
    }]);
    let bytes = make(&doc);
    let got = squash(&extract(&bytes));
    for w in ["spaced", "accented", "mail"] {
        assert!(got.contains(w), "{w} in {got:?}");
    }
    let mut links = pdf_links(&bytes);
    links.sort();
    assert_eq!(
        links,
        vec![
            "https://example.com/a%20b/c",
            "https://example.com/caf%C3%A9/%E6%BC%A2",
            "mailto:j%C3%BCrgen@example.com",
        ]
    );
}

#[test]
fn an_error_is_a_plain_sentence() {
    let doc = Document::default();
    match pdf::compile_source("#import \"@preview/x:0.1.0\": *", &doc, &no_cancel) {
        Err(Error::Damaged(m)) => {
            assert_eq!(m, "Kiln couldn't lay out this document as a PDF.");
        }
        other => panic!("expected Damaged, got {:?}", other.map(|b| b.len())),
    }
}

fn nested_quote(depth: usize) -> Block {
    let mut inner = vec![para("deepest quote")];
    for _ in 0..depth {
        inner = vec![Block::Quote(inner)];
    }
    inner.remove(0)
}

fn nested_list(depth: usize) -> Block {
    let mut block = Block::List {
        ordered: None,
        items: vec![vec![para("deepest item")]],
    };
    for _ in 0..depth {
        block = Block::List {
            ordered: Some(Default::default()),
            items: vec![vec![block]],
        };
    }
    block
}

fn nested_table(depth: usize) -> Block {
    let mut block = para("deepest cell");
    for _ in 0..depth {
        block = Block::Table(Table {
            rows: vec![vec![Cell {
                blocks: vec![block],
                ..Default::default()
            }]],
            ..Default::default()
        });
    }
    block
}

#[test]
fn deep_nesting_lays_out() {
    for depth in [30, 64] {
        for (name, block, word) in [
            ("quote", nested_quote(depth), "deepest quote"),
            ("list", nested_list(depth), "deepest item"),
            ("table", nested_table(depth), "deepest cell"),
        ] {
            let bytes = pdf::to_pdf(&doc_of(vec![block]), &no_cancel)
                .unwrap_or_else(|e| panic!("{name} at depth {depth}: {e}"));
            let got = squash(&extract(&bytes));
            assert!(got.contains(word), "{name} at depth {depth}: {got:?}");
        }
    }
}

/// A sheet of `columns` columns holding about `cells` cells.
fn sheet_of(cells: usize, columns: usize) -> Document {
    let rows = cells / columns;
    let mut book = wide_book(columns, rows);
    // Mixed text and numbers, as a real sheet has.
    for (r, row) in book.sheets[0].rows.iter_mut().enumerate().skip(1) {
        for (c, cell) in row.iter_mut().enumerate() {
            if c % 3 == 1 {
                cell.value = Value::Number((r * 7 + c) as f64 * 1.25);
            }
        }
    }
    book_as_document(&book).unwrap()
}

#[test]
fn a_5k_cell_sheet_converts_in_time() {
    let doc = sheet_of(5_000, 10);
    let start = std::time::Instant::now();
    let bytes = make(&doc);
    let took = start.elapsed();
    assert!(took.as_secs() < 60, "5,000 cells took {took:?}");
    assert!(extract(&bytes).contains("r499c9"));
}

#[test]
fn a_long_table_is_written_in_pieces_and_keeps_its_header() {
    let doc = sheet_of(3_000, 3);
    let markup = pdf::typst_markup(&doc).unwrap();
    assert!(markup.matches("#table(").count() >= 2);
    assert_eq!(
        markup.matches("table.header(repeat: true").count(),
        markup.matches("#table(").count()
    );
    assert!(!markup.contains("auto, auto"));
    let got = extract(&make(&doc));
    assert!(got.contains("r999c2"));
}

/// The size, in bytes, that this process's working set has peaked at.
#[cfg(windows)]
fn peak_working_set() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: the counters struct is plain data, its size is passed, and the
    // pseudo handle of the current process needs no closing.
    unsafe {
        let mut counters: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb);
        counters.PeakWorkingSetSize as u64
    }
}

#[cfg(not(windows))]
fn peak_working_set() -> u64 {
    0
}

/// Run with: cargo test -p kiln-doc --profile timing --test pdf -- --ignored --nocapture timing
#[test]
#[ignore]
fn timing() {
    println!("cells    seconds   peak working set (MB)   pages   bytes");
    // A size over limits::MAX_PDF_CELLS is refused, so the cap bounds this list.
    for cells in [5_000, 20_000, 50_000] {
        let doc = sheet_of(cells, 10);
        let start = std::time::Instant::now();
        let result = pdf::to_pdf(&doc, &no_cancel);
        let secs = start.elapsed().as_secs_f64();
        let peak = peak_working_set() as f64 / 1_048_576.0;
        match result {
            Ok(bytes) => println!(
                "{cells:<8} {secs:<9.1} {peak:<23.0} {:<7} {}",
                page_sizes(&bytes).len(),
                bytes.len()
            ),
            Err(e) => println!("{cells:<8} {secs:<9.1} {peak:<23.0} error: {e}"),
        }
        if secs > 120.0 {
            println!("stopping: the next size would take longer still");
            break;
        }
    }
}

/// Runs `doc` through the writer and prints one measured line.
fn measure(label: &str, doc: &Document) -> f64 {
    let start = std::time::Instant::now();
    let result = pdf::to_pdf_reporting(doc, &no_cancel);
    let secs = start.elapsed().as_secs_f64();
    let peak = peak_working_set() as f64 / 1_048_576.0;
    match result {
        Ok((bytes, left_out)) => println!(
            "{label:<28} {secs:<9.1} {peak:<12.0} pages {} bytes {} left out {left_out}",
            page_sizes(&bytes).len(),
            bytes.len()
        ),
        Err(e) => println!("{label:<28} {secs:<9.1} {peak:<12.0} error: {e}"),
    }
    secs
}

/// The cost of paragraphs: `KILN_TIMING_PARAGRAPHS` lists the counts, comma
/// separated; one line of about 40 bytes each. Run with: cargo test -p
/// kiln-doc --profile timing --test pdf -- --ignored --nocapture timing_paragraphs
#[test]
#[ignore]
fn timing_paragraphs() {
    println!("{:<28} {:<9} {:<12}", "paragraphs", "seconds", "peak MB");
    let counts = std::env::var("KILN_TIMING_PARAGRAPHS")
        .unwrap_or_else(|_| "10000,50000,100000".to_string());
    for n in counts
        .split(',')
        .map(|n| n.trim().parse::<usize>().unwrap())
    {
        let blocks = (0..n)
            .map(|i| para(&format!("Line {i} of the text, a short one.")))
            .collect();
        if measure(&format!("{n}"), &doc_of(blocks)) > 120.0 {
            println!("stopping: the next size would take longer still");
            break;
        }
    }
}

/// The cost of text in few blocks: `KILN_TIMING_TEXT_KB` lists sizes in KB,
/// each as one paragraph of words.
#[test]
#[ignore]
fn timing_one_long_paragraph() {
    println!("{:<28} {:<9} {:<12}", "paragraph KB", "seconds", "peak MB");
    let sizes =
        std::env::var("KILN_TIMING_TEXT_KB").unwrap_or_else(|_| "500,2000,4000".to_string());
    for kb in sizes.split(',').map(|n| n.trim().parse::<usize>().unwrap()) {
        let text = "word and more words ".repeat(kb * 1024 / 20);
        if measure(&format!("{kb}"), &doc_of(vec![para(&text)])) > 120.0 {
            println!("stopping: the next size would take longer still");
            break;
        }
    }
}

/// A JPEG of `side` by `side` pixels in one colour, with `shade` varying it.
fn solid_jpeg(side: u32, shade: u8) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(side, side, image::Rgb([shade, 90, 160]));
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(
            &mut std::io::Cursor::new(&mut out),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    out
}

/// The cost of distinct large pictures: `KILN_TIMING_PICTURES` lists
/// `count x side` pairs such as `10x4000`.
#[test]
#[ignore]
fn timing_pictures() {
    println!(
        "{:<28} {:<9} {:<12}",
        "pictures x side", "seconds", "peak MB"
    );
    let spec =
        std::env::var("KILN_TIMING_PICTURES").unwrap_or_else(|_| "5x3000,20x3000".to_string());
    for one in spec.split(',') {
        let (count, side) = one.trim().split_once('x').unwrap();
        let (count, side): (usize, u32) = (count.parse().unwrap(), side.parse().unwrap());
        let mut doc = Document::default();
        let mut inlines = Vec::new();
        for i in 0..count {
            let id = doc.media.add(
                "image/jpeg",
                solid_jpeg(side, i as u8),
                &format!("p{i}.jpg"),
            );
            inlines.push(Inline::Image {
                media: id,
                alt: format!("picture {i}"),
                width_pt: Some(300.0),
                height_pt: None,
            });
        }
        doc.blocks = inlines
            .into_iter()
            .map(|i| Block::Paragraph {
                content: vec![i],
                align: Align::Left,
            })
            .collect();
        if measure(&format!("{count}x{side}"), &doc) > 180.0 {
            println!("stopping: the next size would take longer still");
            break;
        }
    }
}

/// A JPEG of 4032 by 3024 pixels that looks like a photograph to a decoder:
/// smooth, with fine texture. Each `i` gives different bytes.
fn photo_jpeg(i: usize) -> Vec<u8> {
    let (w, h) = (4032u32, 3024u32);
    let mut img = image::RgbImage::new(w, h);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (fx, fy) = (x as f32, y as f32);
        let tex = ((x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503)) >> 28) as f32;
        *p = image::Rgb([
            (128.0 + 100.0 * (fx / 400.0).sin() + tex) as u8,
            (128.0 + 100.0 * (fy / 300.0).cos() + tex) as u8,
            (90.0 + (fx + fy) / 60.0 + tex + i as f32) as u8,
        ]);
    }
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(
            &mut std::io::Cursor::new(&mut out),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    out
}

/// The cost of phone photos, each shown at the width of the text:
/// `KILN_TIMING_PHOTOS` lists the counts. Every photo is the same picture with
/// its own comment in the file, so they differ in bytes only.
/// Run with: cargo test -p kiln-doc --profile timing --test pdf -- --ignored --nocapture timing_photos
#[test]
#[ignore]
fn timing_photos() {
    println!("{:<28} {:<9} {:<12}", "photos", "seconds", "peak MB");
    let base = photo_jpeg(0);
    let counts = std::env::var("KILN_TIMING_PHOTOS").unwrap_or_else(|_| "10,40".to_string());
    for n in counts
        .split(',')
        .map(|n| n.trim().parse::<usize>().unwrap())
    {
        let mut doc = Document::default();
        let mut blocks = Vec::new();
        for i in 0..n {
            let comment = format!("photo {i}");
            let mut bytes = base[..2].to_vec();
            bytes.extend_from_slice(&[0xFF, 0xFE]);
            bytes.extend_from_slice(&(comment.len() as u16 + 2).to_be_bytes());
            bytes.extend_from_slice(comment.as_bytes());
            bytes.extend_from_slice(&base[2..]);
            let id = doc.media.add("image/jpeg", bytes, &format!("p{i}.jpg"));
            blocks.push(Block::Paragraph {
                content: vec![Inline::Image {
                    media: id,
                    alt: format!("photo {i}"),
                    width_pt: None,
                    height_pt: None,
                }],
                align: Align::Left,
            });
        }
        doc.blocks = blocks;
        if measure(&format!("{n}"), &doc) > 180.0 {
            println!("stopping: the next size would take longer still");
            break;
        }
    }
}

#[test]
fn a_left_cell_in_a_right_aligned_column_says_so() {
    let cell = |s: &str, align| Cell {
        blocks: vec![para(s)],
        align,
        ..Default::default()
    };
    let table = Table {
        rows: vec![
            vec![cell("Total", Align::Left)],
            vec![cell("10", Align::Right)],
            vec![cell("20", Align::Right)],
            vec![cell("30", Align::Right)],
            vec![cell("note", Align::Left)],
        ],
        ..Default::default()
    };
    let doc = doc_of(vec![Block::Table(table)]);
    let markup = pdf::typst_markup(&doc).unwrap();
    assert!(markup.contains("align: (right,)"), "{markup}");
    assert!(markup.contains("table.cell(align: start)"), "{markup}");
    assert!(!markup.contains("align: auto"), "{markup}");
    make(&doc);
}

#[test]
fn a_picture_with_a_good_header_and_a_corrupt_body_is_dropped() {
    let mut bytes = tiny_png()[..33].to_vec();
    bytes.extend_from_slice(&[0xde, 0xad, 0xbe, 0xef, 0x00, 0x11, 0x22, 0x33, 0x44]);
    let mut doc = doc_of(Vec::new());
    let id = doc.media.add("image/png", bytes, "bad.png");
    doc.blocks.push(Block::Paragraph {
        content: vec![
            text("before "),
            Inline::Image {
                media: id,
                alt: "corrupt picture".to_string(),
                width_pt: None,
                height_pt: None,
            },
        ],
        align: Align::Left,
    });
    let bytes = make(&doc);
    assert!(squash(&extract(&bytes)).contains("corrupt picture"));
    assert_eq!(image_count(&lopdf::Document::load_mem(&bytes).unwrap()), 0);
}

#[test]
fn a_stand_in_title_is_in_the_document_info_and_not_on_the_page() {
    let mut doc = doc_of(vec![para("Body words.")]);
    doc.meta.title = Some("report-final".to_string());
    doc.meta.title_is_fallback = true;
    let bytes = make(&doc);
    let text = extract(&bytes);
    assert!(text.contains("Body words."), "{text}");
    assert!(!text.contains("report-final"), "{text}");
    let info = lopdf::Document::load_mem(&bytes).unwrap();
    let info_id = info.trailer.get(b"Info").unwrap().as_reference().unwrap();
    let title = info.get_dictionary(info_id).unwrap().get(b"Title").unwrap();
    let title = format!("{title:?}");
    assert!(
        title.contains("report-final") || title.contains("\0r"),
        "{title}"
    );

    // A title the source gave is printed.
    doc.meta.title_is_fallback = false;
    assert!(extract(&make(&doc)).contains("report-final"));
}
