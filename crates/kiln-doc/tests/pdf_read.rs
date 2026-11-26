//! The PDF structure reader, on PDFs made here with known layouts.

use kiln_doc::model::{Block, Inline, NumStyle, Style};
use kiln_doc::read::pdf::read_pdf;
use lopdf::content::{Content, Operation};
use lopdf::{dictionary, Document, Object, Stream};

/// One thing drawn: text at a place, or a run of text in several fonts.
struct Put {
    x: f32,
    y: f32,
    size: f32,
    /// (font number, text): 1 plain, 2 bold, 3 italic.
    runs: Vec<(u8, &'static str)>,
}

fn put(x: f32, y: f32, size: f32, font: u8, text: &'static str) -> Put {
    Put {
        x,
        y,
        size,
        runs: vec![(font, text)],
    }
}

/// A PDF of Letter pages; each page is the things drawn on it, `y` from the
/// top of the page.
fn make(pages: &[Vec<Put>]) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let mut font = |name: &str| {
        doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => name,
            "Encoding" => "WinAnsiEncoding"
        })
    };
    let f1 = font("Helvetica");
    let f2 = font("Helvetica-Bold");
    let f3 = font("Helvetica-Oblique");
    let fonts = dictionary! { "F1" => f1, "F2" => f2, "F3" => f3 };
    let resources = doc.add_object(dictionary! { "Font" => fonts });
    let mut kids = Vec::new();
    for page in pages {
        let mut ops = Vec::new();
        for p in page {
            ops.push(Operation::new("BT", vec![]));
            ops.push(Operation::new("Td", vec![p.x.into(), (792.0 - p.y).into()]));
            for (f, text) in &p.runs {
                ops.push(Operation::new(
                    "Tf",
                    vec![format!("F{f}").into(), p.size.into()],
                ));
                // WinAnsi: the bullet is 0x95.
                let bytes: Vec<u8> = text
                    .chars()
                    .map(|c| if c == '\u{2022}' { 0x95 } else { c as u8 })
                    .collect();
                ops.push(Operation::new(
                    "Tj",
                    vec![Object::String(bytes, lopdf::StringFormat::Literal)],
                ));
            }
            ops.push(Operation::new("ET", vec![]));
        }
        let content = Content { operations: ops };
        let id = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
        kids.push(
            doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id, "Contents" => id,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "Resources" => resources,
            })
            .into(),
        );
    }
    let count = kids.len() as i64;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => kids, "Count" => count,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// The lines of the plain text of a PDF, as pdf-extract gives it.
fn plain_lines(bytes: &[u8]) -> Vec<String> {
    pdf_extract::extract_text_from_mem(bytes)
        .unwrap()
        .lines()
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect()
}

/// The text of each paragraph of `doc`, which must be paragraphs only.
fn paragraphs(doc: &kiln_doc::Document) -> Vec<String> {
    doc.blocks
        .iter()
        .map(|b| match b {
            Block::Paragraph { content, .. } => text(content),
            other => panic!("not a paragraph: {other:?}"),
        })
        .collect()
}

/// The document read from `bytes`, its looks left out: what these tests check
/// is its structure.
fn read(bytes: &[u8]) -> kiln_doc::Result<kiln_doc::Document> {
    let pdf = Document::load_mem(bytes).unwrap();
    assert!(kiln_doc::read::pdf::forms_are_safe(&pdf));
    let mut doc = read_pdf(&pdf, &|| false)?;
    doc.blocks = unstyled(std::mem::take(&mut doc.blocks));
    Ok(doc)
}

fn unstyled(blocks: Vec<Block>) -> Vec<Block> {
    blocks
        .into_iter()
        .map(|b| match b {
            Block::Styled { block, .. } => unstyled(vec![*block]).remove(0),
            Block::Heading { level, content, id } => Block::Heading {
                level,
                content: unspanned(content),
                id,
            },
            Block::Paragraph { content, align } => Block::Paragraph {
                content: unspanned(content),
                align,
            },
            Block::List { ordered, items } => Block::List {
                ordered,
                items: items.into_iter().map(unstyled).collect(),
            },
            Block::Table(mut t) => {
                for row in &mut t.rows {
                    for cell in row {
                        cell.blocks = unstyled(std::mem::take(&mut cell.blocks));
                    }
                }
                Block::Table(t)
            }
            other => other,
        })
        .collect()
}

fn unspanned(inlines: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::new();
    for i in inlines {
        match i {
            Inline::Span { content, .. } => out.extend(unspanned(content)),
            Inline::Link { href, content } => out.push(Inline::Link {
                href,
                content: unspanned(content),
            }),
            Inline::Text { text, style } => match out.last_mut() {
                Some(Inline::Text { text: t, style: s }) if *s == style => t.push_str(&text),
                _ => out.push(Inline::Text { text, style }),
            },
            other => out.push(other),
        }
    }
    out
}

fn text(content: &[Inline]) -> String {
    content
        .iter()
        .map(|i| match i {
            Inline::Text { text, .. } => text.as_str(),
            _ => "",
        })
        .collect()
}

/// A paragraph of body text of 12 pt, lines 14 pt apart, from `y`.
fn body(y: f32, lines: &[&'static str]) -> Vec<Put> {
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| put(72.0, y + 14.0 * i as f32, 12.0, 1, l))
        .collect()
}

const FULL: &str = "The quick brown fox jumps over the lazy dog and keeps running far away";

#[test]
fn headings_get_levels_by_size_and_body_text_stays_a_paragraph() {
    let mut page = vec![
        put(72.0, 90.0, 28.0, 1, "The Title"),
        put(72.0, 130.0, 18.0, 1, "A Section"),
    ];
    page.extend(body(160.0, &[FULL, FULL, "and a short end."]));
    page.push(put(72.0, 230.0, 18.0, 1, "Another Section"));
    page.push(put(72.0, 260.0, 14.0, 1, "A Subsection"));
    page.extend(body(285.0, &[FULL, "end."]));
    let doc = read(&make(&[page])).unwrap();
    let kinds: Vec<String> = doc
        .blocks
        .iter()
        .map(|b| match b {
            Block::Heading { level, content, .. } => format!("H{level} {}", text(content)),
            Block::Paragraph { .. } => "P".into(),
            _ => "?".into(),
        })
        .collect();
    // The biggest first heading is the title; the sections under it are
    // the first level of headings, as Word has Title and then Heading 1.
    assert_eq!(
        kinds,
        [
            "H1 The Title",
            "H1 A Section",
            "P",
            "H1 Another Section",
            "H2 A Subsection",
            "P"
        ]
    );
}

#[test]
fn wrapped_lines_join_into_one_paragraph_and_a_gap_starts_the_next() {
    let mut page = body(100.0, &[FULL, FULL, "and a short end."]);
    page.extend(body(160.0, &[FULL, "the end."]));
    let doc = read(&make(&[page])).unwrap();
    assert_eq!(doc.blocks.len(), 2, "{:?}", doc.blocks);
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!("a paragraph")
    };
    assert_eq!(text(content), format!("{FULL} {FULL} and a short end."));
}

#[test]
fn a_short_line_ends_its_paragraph_even_with_no_gap() {
    let mut page = body(100.0, &[FULL, FULL, "short."]);
    page.extend(body(142.0, &[FULL, "tail."]));
    let doc = read(&make(&[page])).unwrap();
    assert_eq!(doc.blocks.len(), 2, "{:?}", doc.blocks);
}

#[test]
fn bold_and_italic_runs_are_kept() {
    let page = vec![Put {
        x: 72.0,
        y: 100.0,
        size: 12.0,
        runs: vec![
            (1, "plain "),
            (3, "slanted"),
            (1, " and "),
            (2, "heavy"),
            (
                1,
                " text that goes on and on to fill the line out a good bit more.",
            ),
        ],
    }];
    let doc = read(&make(&[page])).unwrap();
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!("a paragraph")
    };
    let styled: Vec<(String, Style)> = content
        .iter()
        .filter_map(|i| match i {
            Inline::Text { text, style } if !style.is_empty() => Some((text.clone(), *style)),
            _ => None,
        })
        .collect();
    assert_eq!(
        styled,
        [
            ("slanted".to_owned(), Style::ITALIC),
            ("heavy".to_owned(), Style::BOLD)
        ]
    );
    assert!(text(content).starts_with("plain slanted and heavy text"));
}

#[test]
fn bullets_and_numbers_make_lists_and_a_deeper_indent_nests() {
    let mut page = vec![put(72.0, 100.0, 12.0, 1, "Things to do:")];
    page.push(put(90.0, 120.0, 12.0, 1, "\u{2022} first thing"));
    page.push(put(90.0, 134.0, 12.0, 1, "\u{2022} second thing"));
    page.push(put(110.0, 148.0, 12.0, 1, "\u{2022} nested thing"));
    page.push(put(90.0, 162.0, 12.0, 1, "\u{2022} third thing"));
    page.push(put(72.0, 200.0, 12.0, 1, "In order:"));
    page.push(put(90.0, 220.0, 12.0, 1, "1. one"));
    page.push(put(90.0, 234.0, 12.0, 1, "2. two"));
    page.push(put(90.0, 248.0, 12.0, 1, "3. three"));
    let doc = read(&make(&[page])).unwrap();
    let Block::List { ordered, items } = &doc.blocks[1] else {
        panic!("a list: {:?}", doc.blocks)
    };
    assert!(ordered.is_none());
    assert_eq!(items.len(), 3);
    assert!(
        matches!(items[1].last(), Some(Block::List { items, .. }) if items.len() == 1),
        "the nested item: {:?}",
        items[1]
    );
    let Block::List { ordered, items } = &doc.blocks[3] else {
        panic!("a numbered list: {:?}", doc.blocks)
    };
    let o = ordered.expect("numbered");
    assert_eq!((o.start, o.style), (1, NumStyle::Decimal));
    assert_eq!(items.len(), 3);
}

#[test]
fn a_list_item_that_wraps_stays_one_item() {
    let page = vec![
        put(
            90.0,
            100.0,
            12.0,
            1,
            "\u{2022} an item that is long enough to wrap onto a second line of the page",
        ),
        put(108.0, 114.0, 12.0, 1, "right here, and so it is one item."),
        put(90.0, 128.0, 12.0, 1, "\u{2022} next"),
    ];
    let doc = read(&make(&[page])).unwrap();
    let Block::List { items, .. } = &doc.blocks[0] else {
        panic!("a list: {:?}", doc.blocks)
    };
    assert_eq!(items.len(), 2, "{items:?}");
}

#[test]
fn a_word_hyphenated_at_a_line_end_is_joined() {
    let page = body(
        100.0,
        &[
            "The quick brown fox jumps over the lazy dog while the weather is extra-",
            "ordinary weather holds and the afternoon goes on and on.",
        ],
    );
    let doc = read(&make(&[page])).unwrap();
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!("a paragraph")
    };
    assert!(
        text(content).contains("extraordinary weather"),
        "{}",
        text(content)
    );
}

#[test]
fn running_headers_footers_and_page_numbers_are_dropped() {
    let pages: Vec<Vec<Put>> = (0..4)
        .map(|n| {
            let mut page = vec![
                put(72.0, 40.0, 10.0, 1, "Annual Report"),
                put(300.0, 760.0, 10.0, 1, ["1", "2", "3", "4"][n]),
            ];
            page.extend(body(
                100.0,
                &[
                    FULL,
                    FULL,
                    ["alpha ends.", "beta ends.", "gamma ends.", "delta ends."][n],
                ],
            ));
            page
        })
        .collect();
    let doc = read(&make(&pages)).unwrap();
    let all: String = doc
        .blocks
        .iter()
        .map(|b| match b {
            Block::Paragraph { content, .. } => text(content),
            _ => String::new(),
        })
        .collect();
    assert!(!all.contains("Annual Report"), "{all}");
    assert!(!all.contains(" 1 ") && !all.ends_with('4'), "{all}");
    assert!(all.contains("alpha ends.") && all.contains("delta ends."));
}

#[test]
fn a_paragraph_that_runs_over_a_page_break_is_one_paragraph() {
    let p1 = body(680.0, &[FULL, FULL]);
    let p2 = body(72.0, &[FULL, "and it ends here."]);
    let doc = read(&make(&[p1, p2])).unwrap();
    assert_eq!(doc.blocks.len(), 1, "{:?}", doc.blocks);
}

#[test]
fn columns_drawn_row_by_row_are_left_as_lines() {
    let left = "The first column holds one half of the words here";
    let right = "The second column holds the other half of them now";
    let mut page = Vec::new();
    for i in 0..6 {
        page.push(put(72.0, 100.0 + 14.0 * i as f32, 12.0, 1, left));
        page.push(put(320.0, 100.0 + 14.0 * i as f32, 12.0, 1, right));
    }
    let bytes = make(&[page]);
    let doc = read(&bytes).unwrap();
    // One paragraph for each line of the plain text of the page.
    assert_eq!(paragraphs(&doc), plain_lines(&bytes));
}

#[test]
fn table_rows_become_a_table() {
    let mut page = body(100.0, &[FULL, FULL, "and its end."]);
    for (i, (a, b)) in [("Cone", "Temperature"), ("06", "999 C"), ("6", "1222 C")]
        .into_iter()
        .enumerate()
    {
        page.push(put(72.0, 170.0 + 14.0 * i as f32, 12.0, 1, a));
        page.push(put(300.0, 170.0 + 14.0 * i as f32, 12.0, 1, b));
    }
    let doc = read(&make(&[page])).unwrap();
    assert_eq!(doc.blocks.len(), 2, "{:?}", doc.blocks);
    let Block::Table(t) = &doc.blocks[1] else {
        panic!("not a table: {:?}", doc.blocks[1]);
    };
    assert_eq!(t.rows.len(), 3);
    assert!(t.rows.iter().all(|r| r.len() == 2));
    let cell = |r: usize, c: usize| match t.rows[r][c].blocks.first() {
        Some(Block::Paragraph { content, .. }) => text(content),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        (cell(0, 0), cell(0, 1)),
        ("Cone".to_owned(), "Temperature".to_owned())
    );
    assert_eq!(
        (cell(2, 0), cell(2, 1)),
        ("6".to_owned(), "1222 C".to_owned())
    );
}

#[test]
fn a_document_set_all_in_bold_has_no_bold() {
    let mut page = Vec::new();
    for (i, l) in [FULL, FULL, "the end."].iter().enumerate() {
        page.push(put(72.0, 100.0 + 14.0 * i as f32, 12.0, 2, l));
    }
    let doc = read(&make(&[page])).unwrap();
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!("a paragraph: {:?}", doc.blocks)
    };
    assert!(content
        .iter()
        .all(|i| matches!(i, Inline::Text { style, .. } if style.is_empty())));
}

#[test]
fn a_page_with_no_text_is_not_read() {
    let doc = read(&make(&[vec![]]));
    assert!(
        matches!(doc, Err(kiln_doc::Error::Unsupported(_))),
        "{doc:?}"
    );
}

#[test]
fn damaged_pdfs_do_not_panic() {
    let good = make(&[body(100.0, &[FULL, FULL, "end."])]);
    let mut cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        b"%PDF-1.5\n".to_vec(),
        b"%PDF-1.4\n1 0 obj\n<<>>\nendobj\ntrailer\n<</Root 1 0 R>>\n%%EOF".to_vec(),
        good[..good.len() / 2].to_vec(),
        good[..good.len() - 40].to_vec(),
    ];
    // Bytes flipped across the file, and a content stream cut off mid-operator.
    for step in [7usize, 13, 29, 53] {
        let mut b = good.clone();
        let mut i = 20;
        while i < b.len() {
            b[i] ^= 0x5a;
            i += step * 11;
        }
        cases.push(b);
    }
    for (n, bytes) in cases.iter().enumerate() {
        if let Ok(pdf) = Document::load_mem(bytes) {
            if kiln_doc::read::pdf::forms_are_safe(&pdf) {
                // Either way is fine; a panic is not.
                let _ = read_pdf(&pdf, &|| false);
            }
        }
        let _ = n;
    }
}

#[test]
fn nonsense_in_a_content_stream_does_not_panic() {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(
        dictionary! {"Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica"},
    );
    let streams: [&[u8]; 6] = [
        b"BT /F1 12 Tf 0 0 Td (abc) Tj",
        b"BT /F9 12 Tf (abc) Tj ET",
        b"BT /F1 1e30 Tf 1e30 1e30 Td (abc) Tj ET",
        b"BT /F1 -12 Tf 0 0 Td (abc) Tj ET",
        b"BT /F1 12 Tf [(a) 1e9 (b) -1e9 (c)] TJ ET",
        b"q q q q q q Q Q Q Q Q Q Q BT 1 0 0 1 Tm ET",
    ];
    let mut kids = Vec::new();
    for s in streams {
        let id = doc.add_object(Stream::new(dictionary! {}, s.to_vec()));
        kids.push(Object::from(doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! {"Font" => dictionary! {"F1" => font}},
        })));
    }
    let count = kids.len() as i64;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {"Type" => "Pages", "Kids" => kids, "Count" => count}),
    );
    let catalog = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages_id});
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    let pdf = Document::load_mem(&bytes).unwrap();
    let _ = read_pdf(&pdf, &|| false);
}

#[test]
fn a_cancelled_read_is_cancelled() {
    let bytes = make(&[body(100.0, &[FULL, "end."])]);
    let pdf = Document::load_mem(&bytes).unwrap();
    assert!(matches!(
        read_pdf(&pdf, &|| true),
        Err(kiln_doc::Error::Cancelled)
    ));
}

#[test]
fn a_line_that_ended_where_the_next_word_would_fit_ends_its_paragraph() {
    // Nine lines of one paragraph, then a line that goes nearly to the right
    // margin but not to it, and a line that starts with a word that would
    // have fitted at its end: a line that was ended, not one that wrapped.
    let mut lines = vec![FULL; 8];
    lines.push("The quick brown fox jumps over the lazy dog and keeps running far");
    lines.push("A new paragraph begins right here and it goes on for a while.");
    let doc = read(&make(&[body(100.0, &lines)])).unwrap();
    assert_eq!(doc.blocks.len(), 2, "{:?}", doc.blocks);
}

/// The hostile PDFs of the repository's fixtures go through the same body the
/// fuzzer runs.
#[test]
fn the_hostile_fixtures_come_back() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    for name in [
        "hostile/deep-2000.pdf",
        "hostile/deep-30000.pdf",
        "scan.pdf",
        "sample.pdf",
    ] {
        let bytes = std::fs::read(dir.join(name)).unwrap();
        kiln_doc::fuzzing::pdf_read(&bytes);
    }
}

#[test]
fn words_drawn_right_to_left_on_one_baseline_stay_one_line_each() {
    // A right-to-left script draws each word to the left of the one before.
    // Read as lines of their own they would be one paragraph a word, where the
    // plain text has a line.
    let page: Vec<Put> = (0..10)
        .flat_map(|row| {
            [500.0, 420.0, 340.0, 260.0]
                .into_iter()
                .map(move |x| put(x, 100.0 + 14.0 * row as f32, 12.0, 1, "word"))
        })
        .collect();
    let bytes = make(&[page]);
    let doc = read(&bytes).unwrap();
    assert_eq!(paragraphs(&doc), plain_lines(&bytes));
}

#[test]
fn a_four_digit_number_or_a_word_of_roman_letters_at_the_foot_is_text() {
    let mut page = body(100.0, &[FULL, FULL, "the end."]);
    page.push(put(300.0, 740.0, 10.0, 1, "2024"));
    page.push(put(300.0, 755.0, 10.0, 1, "civil"));
    page.push(put(300.0, 770.0, 10.0, 1, "7"));
    let doc = read(&make(&[page])).unwrap();
    let all: String = doc
        .blocks
        .iter()
        .map(|b| match b {
            Block::Paragraph { content, .. } => text(content) + "|",
            _ => String::new(),
        })
        .collect();
    assert!(all.contains("2024") && all.contains("civil"), "{all}");
    assert!(
        !all.contains("|7|") && !all.ends_with("7|"),
        "the page number goes: {all}"
    );
}

#[test]
fn lists_nested_past_the_depth_cap_are_held_to_it() {
    // Each item is 7 pt further in than the one before: 200 levels, on pages
    // of 50 lines.
    let pages: Vec<Vec<Put>> = (0..4)
        .map(|p| {
            (0..50)
                .map(|i| {
                    let n = p * 50 + i;
                    put(
                        72.0 + 7.0 * n as f32,
                        80.0 + 14.0 * i as f32,
                        12.0,
                        1,
                        "\u{2022} item",
                    )
                })
                .collect()
        })
        .collect();
    let doc = read(&make(&pages)).unwrap();
    fn depth(blocks: &[Block]) -> usize {
        blocks
            .iter()
            .map(|b| match b {
                Block::List { items, .. } => 1 + items.iter().map(|i| depth(i)).max().unwrap_or(0),
                _ => 0,
            })
            .max()
            .unwrap_or(0)
    }
    assert!(
        depth(&doc.blocks) <= kiln_doc::limits::MAX_DEPTH,
        "{}",
        depth(&doc.blocks)
    );
}

#[test]
fn turned_text_is_read_as_the_plain_lines_of_the_page() {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(
        dictionary! {"Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica"},
    );
    let content: &[u8] = b"BT /F1 12 Tf 0 1 -1 0 300 100 Tm (First turned line of words) Tj ET \
        BT /F1 12 Tf 0 1 -1 0 320 100 Tm (Second turned line of words) Tj ET";
    let id = doc.add_object(Stream::new(dictionary! {}, content.to_vec()));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! {"Font" => dictionary! {"F1" => font}},
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1
        }),
    );
    let catalog = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages_id});
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    let read = read(&bytes).unwrap();
    assert_eq!(paragraphs(&read), plain_lines(&bytes));
}
