//! The RTF reader, and what reading a written file gives back.

use std::time::{Duration, Instant};

use super::common::{everything, para, tiny_png};
use super::{blocks_text, body, fixture, has_image, hex, no_cancel, plain, read_rtf};
use kiln_doc::limits::MAX_RTF_DEPTH;
use kiln_doc::model::{Align, Block, Cell, Document, Inline, NumStyle, Ordered, Style, Table};
use kiln_doc::normalise::normalise;
use kiln_doc::read::read;
use kiln_doc::write::write;
use kiln_doc::Error;

// -- the fixture and the round trip -------------------------------------

#[test]
fn fixture_rtf_structure() {
    let doc = read_rtf(&fixture("sample.rtf"));
    assert_eq!(doc.meta.title.as_deref(), Some("Kiln fixture"));
    let heading = doc.blocks.iter().find_map(|b| match b {
        Block::Heading {
            level: 1, content, ..
        } => Some(plain(content)),
        _ => None,
    });
    assert_eq!(heading.as_deref(), Some("Kiln fixture"));
    let intro = doc
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::Paragraph { content, .. } => Some(content),
            _ => None,
        })
        .expect("a paragraph");
    assert_eq!(
        plain(intro),
        "A small document with emphasis, strong text and a list:"
    );
    assert!(intro.iter().any(|i| matches!(
        i,
        Inline::Text { text, style } if text == "emphasis" && *style == Style::ITALIC
    )));
    assert!(intro.iter().any(|i| matches!(
        i,
        Inline::Text { text, style } if text == "strong text" && *style == Style::BOLD
    )));
    let list = doc
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::List { ordered, items } => Some((ordered, items)),
            _ => None,
        })
        .expect("a list");
    assert!(list.0.is_none());
    assert_eq!(list.1.len(), 3);
    assert_eq!(blocks_text(&list.1[0]), "clay|");
    assert_eq!(blocks_text(&list.1[1]), "glaze|");
    // The bullet characters of \listtext are dropped.
    assert_eq!(blocks_text(&list.1[2]), "fire|");
    let table = doc
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::Table(t) => Some(t),
            _ => None,
        })
        .expect("a table");
    assert_eq!(table.rows.len(), 3);
    assert_eq!(table.rows[0].len(), 2);
    assert_eq!(blocks_text(&table.rows[0][0].blocks), "Cone|");
    assert_eq!(blocks_text(&table.rows[0][1].blocks), "Temperature|");
    assert_eq!(blocks_text(&table.rows[1][0].blocks), "06|");
    assert!(blocks_text(&table.rows[2][1].blocks).contains("1222 C"));
    assert!(table.widths.is_empty());
    let page = doc.page.expect("a page");
    assert_eq!((page.width_pt, page.height_pt), (612.0, 792.0));
    assert_eq!(page.margins_pt, [72.0; 4]);
    // The bookmark in the last cell is kept as an anchor.
    let last = &table.rows[2][1].blocks;
    assert!(matches!(
        &last[0],
        Block::Paragraph { content, .. } if content.iter().any(|i| matches!(i, Inline::Anchor(a) if a == "kiln-fixture"))
    ));
}

/// What the RTF writer cannot carry: the language of a code block and the
/// language of the document.
fn degrade_for_rtf(blocks: &mut [Block]) {
    for block in blocks.iter_mut() {
        match block {
            Block::Code { lang, .. } => *lang = None,
            Block::List { items, .. } => items.iter_mut().for_each(|i| degrade_for_rtf(i)),
            Block::Quote(inner) => degrade_for_rtf(inner),
            _ => {}
        }
    }
}

#[test]
fn round_trip_rtf() {
    let source = everything();
    let bytes = write(&source, "rtf").unwrap();
    let back = read_rtf(&bytes);
    let mut expected = everything();
    degrade_for_rtf(&mut expected.blocks);
    expected.meta.language = None;
    normalise(&mut expected);
    assert_eq!(back.blocks, expected.blocks);
    assert_eq!(back.media, expected.media);
    assert_eq!(back.meta, expected.meta);
    assert_eq!(back.page, expected.page);
    // The same model gives the same bytes.
    assert_eq!(bytes, write(&source, "rtf").unwrap());
}

#[test]
fn round_trip_keeps_spans_widths_and_ordered_styles() {
    let cell = |s: &str, col: u32, row: u32| Cell {
        blocks: vec![para(s)],
        col_span: col,
        row_span: row,
        align: Align::Center,
    };
    let mut doc = Document::default();
    doc.blocks = vec![
        Block::Table(Table {
            look: None,
            caption: Vec::new(),
            head_rows: 0,
            rows: vec![
                vec![cell("tall", 1, 2), cell("a", 1, 1), cell("b", 1, 1)],
                vec![cell("c", 1, 1), cell("d", 1, 1)],
                vec![cell("wide", 2, 1), cell("e", 1, 1)],
            ],
            widths: vec![0.5, 0.25, 0.25],
        }),
        Block::List {
            ordered: Some(Ordered {
                start: 1,
                style: NumStyle::UpperRoman,
            }),
            items: vec![vec![para("one")], vec![para("two")]],
        },
        Block::List {
            ordered: Some(Ordered {
                start: 7,
                style: NumStyle::LowerAlpha,
            }),
            items: vec![vec![para("seven")]],
        },
    ];
    let back = read_rtf(&write(&doc, "rtf").unwrap());
    let Block::Table(t) = &back.blocks[0] else {
        panic!("{:?}", back.blocks[0])
    };
    assert_eq!(t.rows[0][0].row_span, 2);
    assert_eq!(t.rows[0][0].align, Align::Center);
    assert_eq!(t.rows[1].len(), 2);
    assert_eq!(blocks_text(&t.rows[1][0].blocks), "c|");
    assert_eq!(t.rows[2][0].col_span, 2);
    assert_eq!(t.widths.len(), 3);
    assert!((t.widths[0] - 0.5).abs() < 0.01);
    assert_eq!(back.blocks[1], doc.blocks[1]);
    assert_eq!(back.blocks[2], doc.blocks[2]);
}

// -- text, code pages and escapes ----------------------------------------

#[test]
fn unicode_and_uc_skip() {
    let doc = read_rtf(br"{\rtf1\uc1 caf\u233?}");
    assert_eq!(blocks_text(&doc.blocks), "caf\u{e9}|");
    // \uc0 skips nothing, \uc2 skips two characters, and a skip that is a
    // \'hh escape counts as one.
    assert_eq!(blocks_text(&body(r"\uc0 a\u233 b").blocks), "a\u{e9}b|");
    assert_eq!(blocks_text(&body(r"\uc2 a\u233 xyb").blocks), "a\u{e9}b|");
    assert_eq!(blocks_text(&body(r"\uc1 a\u233\'e9b").blocks), "a\u{e9}b|");
    // A negative number is a 16-bit value, and a surrogate pair is one
    // character. \uc is scoped by its group.
    assert_eq!(blocks_text(&body(r"\u-3913?").blocks), "\u{f0b7}|");
    assert_eq!(
        blocks_text(&body(r"\u-10179?\u-8704?").blocks),
        "\u{1f600}|"
    );
    assert_eq!(
        blocks_text(&body(r"{\uc0 \u233}\u233?z").blocks),
        "\u{e9}\u{e9}z|"
    );
}

#[test]
fn cp1251_font_charset() {
    let doc = read_rtf(br"{\rtf1\ansi\ansicpg1252{\fonttbl{\f0\fcharset204 Arial;}{\f1\fcharset0 Arial;}}\f0 \'e0\f1 \'e0}");
    assert_eq!(blocks_text(&doc.blocks), "\u{430}\u{e0}|");
    // \cpg in the font entry wins over its charset.
    let doc = read_rtf(br"{\rtf1\ansi{\fonttbl{\f0\fcharset0\cpg1251 Arial;}}\f0 \'e0}");
    assert_eq!(blocks_text(&doc.blocks), "\u{430}|");
    // Two-byte code pages read their pairs together.
    let doc = read_rtf(br"{\rtf1\ansi{\fonttbl{\f0\fcharset128 MS Mincho;}}\f0 \'93\'fa\'96\'7b}");
    assert_eq!(blocks_text(&doc.blocks), "\u{65e5}\u{672c}|");
    // With no font, \ansicpg decides, and raw high bytes count as escapes.
    let doc = read_rtf(b"{\\rtf1\\ansi\\ansicpg1251 \xe0\\'e1}");
    assert_eq!(blocks_text(&doc.blocks), "\u{430}\u{431}|");
}

#[test]
fn symbols_and_special_characters() {
    let doc = body(
        r"a\~b\emdash\endash\lquote\rquote\ldblquote\rdblquote\bullet\tab c\line d \{\}\\ e\'e9",
    );
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!()
    };
    assert_eq!(
        plain(content),
        "a\u{a0}b\u{2014}\u{2013}\u{2018}\u{2019}\u{201c}\u{201d}\u{2022}\tc\nd {}\\ e\u{e9}"
    );
}

#[test]
fn paragraphs_runs_and_styles() {
    let doc = body(
        r"plain {\b bold {\i both}} {\ul u}{\ulnone n}{\strike s}{\super up}{\sub dn}{\scaps sc}\par {\b0 x}{\i0 y}\par",
    );
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!()
    };
    let runs: Vec<(String, Style)> = content
        .iter()
        .filter_map(|i| match i {
            Inline::Text { text, style } => Some((text.clone(), *style)),
            _ => None,
        })
        .collect();
    assert_eq!(runs[0], ("plain ".to_string(), Style::empty()));
    assert_eq!(runs[1], ("bold ".to_string(), Style::BOLD));
    assert_eq!(runs[2], ("both".to_string(), Style::BOLD | Style::ITALIC));
    assert!(runs.contains(&("u".to_string(), Style::UNDERLINE)));
    assert!(runs.contains(&("n".to_string(), Style::empty())));
    assert!(runs.contains(&("s".to_string(), Style::STRIKE)));
    assert!(runs.contains(&("up".to_string(), Style::SUP)));
    assert!(runs.contains(&("dn".to_string(), Style::SUB)));
    assert!(runs.contains(&("sc".to_string(), Style::SMALLCAPS)));
    assert_eq!(blocks_text(&doc.blocks[1..]), "xy|");
}

#[test]
fn hidden_text_and_unknown_destinations_are_dropped() {
    let doc = body(
        r"a{\v hidden}b{\*\unknowndest secret {\b more}}c{\fonttbl{\f0 Arial;}}d{\colortbl;\red0\green0\blue0;}e{\header Head}f\par",
    );
    assert_eq!(blocks_text(&doc.blocks), "abcdef|");
}

#[test]
fn alignment_page_breaks_and_rules() {
    let doc = body(
        r"\pard\qc c\par \pard\qr r\par \pard\qj j\par \pard l\par \pard\page\par after\par \pard\brdrb\brdrs\brdrw10 \par end\par",
    );
    let aligns: Vec<Align> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Paragraph { align, .. } => Some(*align),
            _ => None,
        })
        .collect();
    assert_eq!(
        aligns,
        [
            Align::Center,
            Align::Right,
            Align::Justify,
            Align::Left,
            Align::Left,
            Align::Left
        ]
    );
    assert!(matches!(doc.blocks[4], Block::PageBreak));
    assert!(matches!(doc.blocks[6], Block::Rule));
    assert_eq!(doc.blocks.len(), 8, "{:?}", doc.blocks);
}

#[test]
fn info_page_setup_and_authors() {
    let doc = body(
        r"{\info{\title A title}{\author Ann; Bob}{\creatim\yr2026\mo3\dy9\hr1\min2}}\paperw11906\paperh16838\margl1000\margr1100\margt1200\margb1300 text\par",
    );
    assert_eq!(doc.meta.title.as_deref(), Some("A title"));
    assert_eq!(doc.meta.authors, ["Ann", "Bob"]);
    assert_eq!(doc.meta.date.as_deref(), Some("2026-03-09"));
    let page = doc.page.unwrap();
    assert_eq!((page.width_pt, page.height_pt), (595.3, 841.9));
    assert_eq!(page.margins_pt, [60.0, 55.0, 65.0, 50.0]);
}

// -- headings, lists, tables --------------------------------------------

#[test]
fn headings_come_from_outline_levels_and_style_names() {
    let doc = body(
        r"{\stylesheet{\s0 Normal;}{\s1\sbasedon0\outlinelevel0 heading 1;}{\s2\sbasedon1 My heading;}{\s3 Title;}{\s4\sbasedon3 Author;}{\s5 Heading 3;}{\s6\sbasedon0\outlinelevel9 Body;}}
\pard\s1 One\par \pard\s2 Two\par \pard\s3 TheTitle\par \pard\s4 AuthorLine\par \pard\s5 Three\par \pard\outlinelevel2 Direct\par \pard\s1\outlinelevel9 Not\par \pard\s6 Body\par \pard Plain\par",
    );
    let heads: Vec<(u8, String)> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Heading { level, content, .. } => Some((*level, plain(content))),
            _ => None,
        })
        .collect();
    assert_eq!(
        heads,
        [
            (1, "One".to_string()),
            (1, "Two".to_string()),
            (1, "TheTitle".to_string()),
            (3, "Three".to_string()),
            (3, "Direct".to_string()),
        ]
    );
    assert_eq!(blocks_text(&doc.blocks[3..4]), "AuthorLine|");
    assert!(doc
        .blocks
        .iter()
        .skip(6)
        .all(|b| matches!(b, Block::Paragraph { .. })));
    // Without an info title, the first Title paragraph names the document.
    assert_eq!(doc.meta.title.as_deref(), Some("TheTitle"));
}

#[test]
fn lists_come_from_the_list_tables() {
    let doc = body(
        r"{\*\listtable{\list\listtemplateid1{\listlevel\levelnfc0\levelstartat5{\leveltext\'02\'00.;}{\levelnumbers\'01;}}{\listlevel\levelnfc23\levelstartat1{\leveltext\'01\u8226 ?;}{\levelnumbers;}}\listid10}{\list{\listlevel\levelnfc4\levelstartat1{\leveltext\'02\'00.;}{\levelnumbers\'01;}}\listid20}}
{\*\listoverridetable{\listoverride\listid10\listoverridecount0\ls1}{\listoverride\listid20\listoverridecount0\ls2}}
\pard\ls1\ilvl0{\listtext 5.\tab}five\par \pard\ls1\ilvl0 six\par \pard\ls1\ilvl1 sub\par \pard\ls1\ilvl0 seven\par \pard\ls2\ilvl0 alpha\par \pard after\par",
    );
    assert_eq!(doc.blocks.len(), 3, "{:?}", doc.blocks);
    let Block::List { ordered, items } = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks[0])
    };
    assert_eq!(
        *ordered,
        Some(Ordered {
            start: 5,
            style: NumStyle::Decimal
        })
    );
    assert_eq!(items.len(), 3);
    assert_eq!(blocks_text(&items[0]), "five|");
    let Block::List { ordered: inner, .. } = &items[1][1] else {
        panic!("{:?}", items[1])
    };
    assert!(inner.is_none());
    assert_eq!(blocks_text(&items[1]), "six|sub|");
    let Block::List { ordered, .. } = &doc.blocks[1] else {
        panic!()
    };
    assert_eq!(ordered.unwrap().style, NumStyle::LowerAlpha);
    assert_eq!(blocks_text(&doc.blocks[2..]), "after|");
}

#[test]
fn a_numbered_list_goes_on_after_a_paragraph_interrupts_it() {
    let doc = body(
        r"{\*\listtable{\list\listtemplateid1{\listlevel\levelnfc0\levelstartat1{\leveltext\'02\'00.;}{\levelnumbers\'01;}}\listid10}}
{\*\listoverridetable{\listoverride\listid10\listoverridecount0\ls1}}
\pard\ls1\ilvl0 one\par \pard\ls1\ilvl0 two\par \pard between\par \pard\ls1\ilvl0 three\par",
    );
    assert_eq!(doc.blocks.len(), 3, "{:?}", doc.blocks);
    let Block::List { ordered, .. } = &doc.blocks[2] else {
        panic!("{:?}", doc.blocks[2])
    };
    assert_eq!(ordered.unwrap().start, 3);
}

#[test]
fn cell_edges_at_the_extremes_of_the_range_do_not_overflow() {
    let doc = body(
        r"\trowd\cellx-2147483000\cellx2147483000\pard\intbl a\cell b\cell\row \pard after\par",
    );
    assert_eq!(doc.blocks.len(), 2, "{:?}", doc.blocks);
}

#[test]
fn tables_with_merges_header_rows_and_widths() {
    let doc = body(
        r"\trowd\trhdr\clmgf\cellx1000\clmrg\cellx2000\cellx4000\pard\intbl A\cell\pard\intbl\cell\pard\intbl B\cell\row
\trowd\clvmgf\cellx1000\cellx2000\cellx4000\pard\intbl C\cell D\cell E\cell\row
\trowd\clvmrg\cellx1000\cellx2000\cellx4000\pard\intbl\cell F\cell G\cell\row
\pard after\par",
    );
    assert_eq!(doc.blocks.len(), 2, "{:?}", doc.blocks);
    let Block::Table(t) = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks[0])
    };
    assert_eq!(t.head_rows, 1);
    assert_eq!(t.rows.len(), 3);
    // The first row's merged cell covers two of the three grid columns.
    assert_eq!(t.rows[0].len(), 2);
    assert_eq!(t.rows[0][0].col_span, 2);
    assert_eq!(blocks_text(&t.rows[0][0].blocks), "A|");
    assert_eq!(blocks_text(&t.rows[0][1].blocks), "B|");
    assert_eq!(t.rows[1][0].row_span, 2);
    // The cell under the tall one is not in the row, and nothing pads it.
    assert_eq!(t.rows[2].len(), 2);
    assert_eq!(blocks_text(&t.rows[2][0].blocks), "F|");
    // The columns are 1000, 1000 and 2000 wide.
    assert_eq!(t.widths.len(), 3);
    assert!((t.widths[2] - 0.5).abs() < 0.01);
    assert_eq!(blocks_text(&doc.blocks[1..]), "after|");
}

#[test]
fn a_row_with_no_cells_is_skipped_and_tables_end_at_the_next_paragraph() {
    let doc = body(
        r"\trowd\row \trowd\cellx500\pard\intbl x\cell\row \pard mid\par \trowd\cellx500\pard\intbl y\cell\row",
    );
    assert_eq!(doc.blocks.len(), 3);
    let Block::Table(t) = &doc.blocks[0] else {
        panic!()
    };
    assert_eq!(t.rows.len(), 1);
    assert!(matches!(&doc.blocks[1], Block::Paragraph { .. }));
    assert!(matches!(&doc.blocks[2], Block::Table(_)));
}

#[test]
fn nested_tables_are_flattened_into_the_cell() {
    let doc = body(
        r"\trowd\cellx2000\pard\intbl outer\par \itap2 inner\nestcell\nestrow{\*\nesttableprops\trowd\cellx500\nestrow}\cell\row",
    );
    let Block::Table(t) = &doc.blocks[0] else {
        panic!()
    };
    assert_eq!(t.rows.len(), 1);
    assert_eq!(blocks_text(&t.rows[0][0].blocks), "outer|inner|");
}

#[test]
fn quotes_code_and_captions_come_from_style_names() {
    let doc = body(
        r"{\stylesheet{\s0 Normal;}{\s1 Block Text;}{\s2 Source Code;}{\s3 caption;}{\*\cs4 Verbatim Char;}{\cs5 Verbatim Char;}}
\pard\s1 q1\par \pard\s1 q2\par \pard\s2 line1\line  line2\par \pard\s2 line3\par \pard\s3 Cap\par \trowd\cellx500\pard\intbl c\cell\row \pard x {\cs5 mono}\par",
    );
    assert_eq!(doc.blocks.len(), 4, "{:?}", doc.blocks);
    assert!(matches!(&doc.blocks[0], Block::Quote(q) if q.len() == 2));
    assert_eq!(
        doc.blocks[1],
        Block::Code {
            text: "line1\n line2\nline3".to_string(),
            lang: None
        }
    );
    let Block::Table(t) = &doc.blocks[2] else {
        panic!("{:?}", doc.blocks[2])
    };
    assert_eq!(plain(&t.caption), "Cap");
    let Block::Paragraph { content, .. } = &doc.blocks[3] else {
        panic!()
    };
    assert!(content
        .iter()
        .any(|i| matches!(i, Inline::Text { text, style } if text == "mono" && style.contains(Style::CODE))));
}

// -- fields, notes, bookmarks --------------------------------------------

#[test]
fn hyperlink_fields_become_links_and_other_fields_keep_their_text() {
    let doc = body(
        r#"{\field{\*\fldinst{HYPERLINK "https://a.example/x"}}{\fldrslt{\ul link text}}} {\field{\*\fldinst HYPERLINK \\l "mark"}{\fldrslt jump}} {\field{\*\fldinst HYPERLINK "javascript:alert(1)"}{\fldrslt bad}} {\field{\*\fldinst INCLUDETEXT "C:\\secret.txt"}{\fldrslt included}} {\field{\*\fldinst PAGE}{\fldrslt 7}} {\field{\*\fldinst HYPERLINK "mailto:a@b.example"}{\fldrslt mail}}\par"#,
    );
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!()
    };
    let links: Vec<(&str, String, Style)> = content
        .iter()
        .filter_map(|i| match i {
            Inline::Link { href, content } => {
                let style = match &content[0] {
                    Inline::Text { style, .. } => *style,
                    _ => Style::empty(),
                };
                Some((href.as_str(), plain(content), style))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        links,
        [
            (
                "https://a.example/x",
                "link text".to_string(),
                Style::empty()
            ),
            ("#mark", "jump".to_string(), Style::empty()),
            ("mailto:a@b.example", "mail".to_string(), Style::empty()),
        ]
    );
    assert_eq!(plain(content), "link text jump bad included 7 mail");
}

#[test]
fn objects_and_data_are_never_read() {
    let doc = body(
        r"Before {\object\objemb{\*\objclass Foo}{\*\objdata 0105000002000000}{\result {\rtlch fallback}}} After {\*\datafield 00d0c9ea} end\par",
    );
    let text = blocks_text(&doc.blocks);
    assert!(text.contains("Before") && text.contains("After") && text.contains("end"));
    assert!(
        !text.contains("fallback") && !text.contains("0105"),
        "{text}"
    );
    assert!(doc.media.items().is_empty());
}

#[test]
fn footnotes_and_bookmarks() {
    let doc = body(
        r"\pard\outlinelevel0 {\*\bkmkstart top}Head{\*\bkmkend top}\par \pard text{\super\chftn}{\footnote\pard\plain {\super\chftn} The note.\par A second.\par} and {\*\bkmkstart mid}{\*\bkmkend mid}more\par",
    );
    let Block::Paragraph { content, .. } = &doc.blocks[1] else {
        panic!("{:?}", doc.blocks)
    };
    assert_eq!(plain(content), "text and more");
    let Some(Inline::Note(note)) = content.iter().find(|i| matches!(i, Inline::Note(_))) else {
        panic!("{content:?}")
    };
    assert_eq!(blocks_text(note), "The note.|A second.|");
    assert!(content
        .iter()
        .any(|i| matches!(i, Inline::Anchor(a) if a == "mid")));
    // A bookmark at the start of a heading is its id.
    assert!(matches!(&doc.blocks[0], Block::Heading { id: Some(id), .. } if id == "top"));
}

// -- pictures ------------------------------------------------------------

#[test]
fn pictures_are_decoded_checked_and_sized() {
    let png = tiny_png();
    let doc = body(&format!(
        r"{{\pict\pngblip\picwgoal3000\pichgoal1500\picscalex50\picscaley100 {}}}\par",
        hex(&png)
    ));
    assert_eq!(doc.media.items().len(), 1);
    assert_eq!(doc.media.items()[0].mime, "image/png");
    assert_eq!(doc.media.items()[0].bytes, png);
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks)
    };
    let Inline::Image {
        width_pt,
        height_pt,
        ..
    } = &content[0]
    else {
        panic!("{content:?}")
    };
    assert_eq!((*width_pt, *height_pt), (Some(75.0), Some(75.0)));
    // Pictures that are not PNG or JPEG, or that do not decode, are dropped.
    for blip in [r"\wmetafile8", r"\emfblip", r"\dibitmap0", r"\pngblip"] {
        let doc = body(&format!(r"a{{\pict{blip} 0102030405060708}}b\par"));
        assert_eq!(blocks_text(&doc.blocks), "ab|", "{blip}");
        assert!(doc.media.items().is_empty(), "{blip}");
    }
    // A \bin picture holds raw bytes, which may look like RTF syntax.
    let mut raw = format!(r"{{\rtf1{{\pict\pngblip\bin{} ", png.len()).into_bytes();
    raw.extend_from_slice(&png);
    raw.extend_from_slice(b"}}");
    let doc = read_rtf(&raw);
    assert_eq!(doc.media.items().len(), 1);
    assert!(has_image(&doc.blocks));
}

#[test]
fn a_picture_that_word_writes_twice_is_read_once() {
    let png = hex(&tiny_png());
    let doc = body(&format!(
        r"a{{\*\shppict{{\pict\pngblip {png}}}}}{{\nonshppict{{\pict\pngblip {png}}}}}b\par"
    ));
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks)
    };
    assert_eq!(
        content
            .iter()
            .filter(|i| matches!(i, Inline::Image { .. }))
            .count(),
        1,
        "{content:?}"
    );
}

#[test]
fn damaged_variants_of_real_files_never_panic() {
    let mut seeds = vec![
        fixture("sample.rtf"),
        fixture("hostile/linked.rtf"),
        write(&everything(), "rtf").unwrap(),
    ];
    seeds.push(br"{\rtf1{\fonttbl{\f0 A;}}{\stylesheet{\s1 heading 1;}}\trowd\cellx9\pard\intbl x\cell\row{\field{\*\fldinst HYPERLINK \l x}{\fldrslt y}}{\pict\pngblip 89504e47}\u-1?\'e9}".to_vec());
    let edits: [&[u8]; 12] = [
        b"\\",
        b"{",
        b"}",
        b"\\'",
        b"\\*",
        b"\\bin5 ",
        b"\\u-9?",
        b"\\uc9",
        b"\\cell",
        b"\\row",
        b"\\pard\\intbl",
        b"\xff\xfe",
    ];
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let start = Instant::now();
    for seed in &seeds {
        for _ in 0..150 {
            let mut bytes = seed.clone();
            for _ in 0..1 + next() % 4 {
                let at = (next() as usize) % bytes.len().max(1);
                match next() % 3 {
                    0 => {
                        let end = (at + 1 + (next() as usize) % 8).min(bytes.len());
                        bytes.drain(at..end);
                    }
                    1 => {
                        let edit = edits[(next() as usize) % edits.len()];
                        bytes.splice(at..at, edit.iter().copied());
                    }
                    _ => {
                        let end = (at + (next() as usize) % 64).min(bytes.len());
                        let copy = bytes[at..end].to_vec();
                        bytes.splice(at..at, copy);
                    }
                }
            }
            // Any result is fine; a panic is not.
            let _ = read(&bytes, "rtf", None, &no_cancel);
            if bytes.len() > 4 {
                let _ = read(&bytes[..bytes.len() / 2], "rtf", None, &no_cancel);
            }
        }
    }
    assert!(start.elapsed() < Duration::from_secs(60));
}

#[test]
fn bin_longer_than_file_is_damaged() {
    let err = read(
        br"{\rtf1{\pict\pngblip\bin99 abc}}",
        "rtf",
        None,
        &no_cancel,
    )
    .unwrap_err();
    assert!(matches!(err, Error::Damaged(_)), "{err:?}");
    let err = read(
        br"{\rtf1{\*\skipped\bin100000000 }}",
        "rtf",
        None,
        &no_cancel,
    )
    .unwrap_err();
    assert!(matches!(err, Error::Damaged(_)), "{err:?}");
    let err = read(br"{\rtf1\bin-5 x}", "rtf", None, &no_cancel).unwrap_err();
    assert!(matches!(err, Error::Damaged(_)), "{err:?}");
    // Exactly the rest of the file is fine.
    assert!(read(br"{\rtf1\bin3 }}}", "rtf", None, &no_cancel).is_ok());
}

// -- hostile and damaged input -------------------------------------------

#[test]
fn nested_10000_groups_is_damaged_fast() {
    let mut bytes = b"{\\rtf1".to_vec();
    bytes.extend(std::iter::repeat_n(b'{', 10_000));
    bytes.extend(b"deep");
    bytes.extend(std::iter::repeat_n(b'}', 10_000));
    bytes.push(b'}');
    let start = Instant::now();
    let err = read(&bytes, "rtf", None, &no_cancel).unwrap_err();
    assert!(matches!(err, Error::Damaged(_)), "{err:?}");
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[test]
fn the_group_depth_limit_is_exact() {
    let nested = |extra: usize| {
        let mut bytes = b"{\\rtf1 ".to_vec();
        bytes.extend(std::iter::repeat_n(b'{', extra));
        bytes.extend(b"deep");
        bytes.extend(std::iter::repeat_n(b'}', extra));
        bytes.push(b'}');
        bytes
    };
    // The root group is the first level.
    assert!(read(&nested(MAX_RTF_DEPTH - 1), "rtf", None, &no_cancel).is_ok());
    let err = read(&nested(MAX_RTF_DEPTH), "rtf", None, &no_cancel).unwrap_err();
    assert!(matches!(err, Error::Damaged(_)), "{err:?}");
}

#[test]
fn linked_and_remote_fixtures_fetch_nothing() {
    for name in ["hostile/linked.rtf", "hostile/remote.rtf"] {
        let doc = read(&fixture(name), "rtf", None, &no_cancel).unwrap();
        assert!(doc.media.items().is_empty(), "{name}");
        assert!(!has_image(&doc.blocks), "{name}");
        let text = blocks_text(&doc.blocks);
        assert!(text.contains("picture"), "{name}: {text}");
    }
    let doc = read(&fixture("hostile/linked.rtf"), "rtf", None, &no_cancel).unwrap();
    assert_eq!(
        blocks_text(&doc.blocks),
        "Before the picture.|After the picture.|"
    );
}

#[test]
fn not_rtf_and_truncated_files() {
    for bytes in [&b""[..], b"hello", b"{\\rt", b"PK\x03\x04"] {
        let err = read(bytes, "rtf", None, &no_cancel).unwrap_err();
        assert!(matches!(err, Error::Damaged(_)), "{bytes:?}: {err:?}");
    }
    // Unbalanced groups, a trailing backslash and text after the end are
    // read as far as they go.
    let doc = read_rtf(br"{\rtf1 {\b open text\par next");
    assert_eq!(blocks_text(&doc.blocks), "open text|next|");
    assert_eq!(blocks_text(&read_rtf(br"{\rtf1 a}b}\par c\").blocks), "a|");
}

#[test]
fn mac_text_is_read_as_mac_roman() {
    let doc = read_rtf(br"{\rtf1\mac caf\'8e}");
    assert_eq!(blocks_text(&doc.blocks), "caf\u{e9}|");
}

#[test]
fn cancel_is_honoured() {
    let err = read(br"{\rtf1 a}", "rtf", None, &|| true).unwrap_err();
    assert!(matches!(err, Error::Cancelled));
}
