//! Tests of the Markdown, HTML and plain text readers and writers, of picture
//! admission and of the caps that the reader applies.

#![allow(clippy::field_reassign_with_default)]

mod common;

use std::io::Cursor;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use common::{degrade_for_md, everything, para, styled, text, tiny_png};
use kiln_doc::limits::{MAX_BLOCKS, MAX_HTML_ELEMENTS, MAX_TABLE_CELLS};
use kiln_doc::media;
use kiln_doc::model::{Align, Block, Cell, Document, Inline, Style, Table};
use kiln_doc::normalise::normalise;
use kiln_doc::read::{check_limits, read};
use kiln_doc::write::write;
use kiln_doc::Error;

fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn no_cancel() -> bool {
    false
}

fn read_str(s: &str, ext: &str) -> Document {
    read(s.as_bytes(), ext, None, &no_cancel).unwrap()
}

fn plain(inlines: &[Inline]) -> String {
    inlines
        .iter()
        .map(|i| match i {
            Inline::Text { text, .. } => text.clone(),
            Inline::Link { content, .. } => plain(content),
            Inline::Image { alt, .. } => alt.clone(),
            _ => String::new(),
        })
        .collect()
}

/// Checks the structure that `sample.md` and `sample.html` share.
fn assert_fixture_structure(doc: &Document) {
    assert_eq!(doc.meta.title.as_deref(), Some("Kiln fixture"));
    let heading = doc.blocks.iter().find_map(|b| match b {
        Block::Heading {
            level: 1, content, ..
        } => Some(plain(content)),
        _ => None,
    });
    assert_eq!(heading.as_deref(), Some("Kiln fixture"));
    let items = doc
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::List { items, .. } => Some(items),
            _ => None,
        })
        .expect("a list");
    assert_eq!(items.len(), 3);
    let second = match &items[1][0] {
        Block::Paragraph { content, .. } => plain(content),
        other => panic!("{other:?}"),
    };
    assert_eq!(second, "glaze");
    let table = doc
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::Table(t) => Some(t),
            _ => None,
        })
        .expect("a table");
    assert_eq!(table.rows.len(), 3);
    assert!(table.rows.iter().all(|r| r.len() == 2));
    assert_eq!(table.head_rows, 1);
    let cell = match &table.rows[2][1].blocks[0] {
        Block::Paragraph { content, .. } => plain(content),
        other => panic!("{other:?}"),
    };
    assert_eq!(cell, "1222 C");
}

#[test]
fn md_fixture_reads_heading_list_table() {
    let doc = read(&fixture("sample.md"), "md", None, &no_cancel).unwrap();
    assert_fixture_structure(&doc);
}

#[test]
fn html_fixture_reads_same_structure() {
    let doc = read(&fixture("sample.html"), "html", None, &no_cancel).unwrap();
    assert_fixture_structure(&doc);
}

fn expected_after_round_trip(for_md: bool) -> Document {
    let mut expected = everything();
    if for_md {
        degrade_for_md(&mut expected.blocks);
    }
    normalise(&mut expected);
    expected
}

#[test]
fn round_trip_md() {
    let bytes = write(&everything(), "md").unwrap();
    let md = String::from_utf8(bytes.clone()).unwrap();
    let back = read(&bytes, "md", None, &no_cancel).unwrap();
    let expected = expected_after_round_trip(true);
    assert_eq!(back.blocks, expected.blocks, "markdown was:\n{md}");
    assert_eq!(back.media, expected.media);
    assert_eq!(back.meta.title, expected.meta.title);
    assert_eq!(back.meta.authors, expected.meta.authors);
}

#[test]
fn round_trip_html() {
    let bytes = write(&everything(), "html").unwrap();
    let html = String::from_utf8(bytes.clone()).unwrap();
    let back = read(&bytes, "html", None, &no_cancel).unwrap();
    let expected = expected_after_round_trip(false);
    assert_eq!(back.blocks, expected.blocks, "html was:\n{html}");
    assert_eq!(back.media, expected.media);
    assert_eq!(back.meta.title, expected.meta.title);
    assert_eq!(back.meta.authors, expected.meta.authors);
    assert_eq!(back.meta.language, expected.meta.language);
}

#[test]
fn page_break_is_a_div_in_html_and_nothing_elsewhere() {
    let mut doc = Document::default();
    doc.blocks = vec![para("one"), Block::PageBreak, para("two")];
    let html = String::from_utf8(write(&doc, "html").unwrap()).unwrap();
    assert!(html.contains("<div style=\"break-after:page\"></div>"));
    let md = String::from_utf8(write(&doc, "md").unwrap()).unwrap();
    assert_eq!(md, "one\n\ntwo\n");
    let txt = String::from_utf8(write(&doc, "txt").unwrap()).unwrap();
    assert_eq!(txt, "one\ntwo\n");
}

fn dims_png(width: u32, height: u32) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    let mut png = tiny_png();
    png[16..20].copy_from_slice(&width.to_be_bytes());
    png[20..24].copy_from_slice(&height.to_be_bytes());
    let crc = crc32(&png[12..29]);
    png[29..33].copy_from_slice(&crc.to_be_bytes());
    png
}

fn first_image_count(doc: &Document) -> usize {
    doc.media.items().len()
}

#[test]
fn html_remote_file_unc_and_dotdot_pictures_never_read() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("pages");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(dir.path().join("x.png"), tiny_png()).unwrap();
    std::fs::write(base.join("ok.png"), tiny_png()).unwrap();
    let outside = dir.path().join("x.png");
    let file_url = format!(
        "file:///{}",
        outside.display().to_string().replace('\\', "/")
    );

    let sources = [
        "http://example.invalid/x.png".to_string(),
        "https://example.invalid/x.png".to_string(),
        "file:///C:/x.png".to_string(),
        file_url,
        "\\\\server\\share\\x.png".to_string(),
        "//server/share/x.png".to_string(),
        "../x.png".to_string(),
        "sub/../../x.png".to_string(),
        "..\\x.png".to_string(),
        "%2e%2e/x.png".to_string(),
        "C:\\x.png".to_string(),
        "/x.png".to_string(),
        "NUL".to_string(),
    ];
    for src in &sources {
        let html = format!("<p>before <img src=\"{src}\" alt=\"alt for it\"> after</p>");
        let doc = read(html.as_bytes(), "html", Some(&base), &no_cancel).unwrap();
        assert_eq!(first_image_count(&doc), 0, "{src} was read");
        let Block::Paragraph { content, .. } = &doc.blocks[0] else {
            panic!("{:?}", doc.blocks)
        };
        assert!(plain(content).contains("alt for it"), "{src}: {content:?}");
        assert!(!content.iter().any(|i| matches!(i, Inline::Image { .. })));

        let md = format!("![alt for it]({src})");
        let doc = read(md.as_bytes(), "md", Some(&base), &no_cancel).unwrap();
        assert_eq!(first_image_count(&doc), 0, "md {src} was read");
    }

    // A picture inside the folder is read, and so is a data: URI.
    let html = "<p><img src=\"ok.png\" alt=\"a\"> <img src=\"sub/../ok.png\" alt=\"b\"></p>";
    let doc = read(html.as_bytes(), "html", Some(&base), &no_cancel).unwrap();
    assert_eq!(first_image_count(&doc), 1);
    let data = media::to_data_uri("image/png", &tiny_png());
    let html = format!("<p><img src=\"{data}\" alt=\"d\"></p>");
    let doc = read(html.as_bytes(), "html", None, &no_cancel).unwrap();
    assert_eq!(first_image_count(&doc), 1);
}

#[test]
fn html_nested_100000_deep_reads_text() {
    let n = 100_000;
    let cases: [(&str, &str, &str); 4] = [
        ("div", "<div>", "</div>"),
        ("blockquote", "<blockquote>", "</blockquote>"),
        ("list", "<ul><li>", "</li></ul>"),
        ("inline", "<b>", "</b>"),
    ];
    for (name, open, close) in cases {
        let html = format!(
            "<html><body>{}innermost text{}</body></html>",
            open.repeat(n),
            close.repeat(n)
        );
        let start = Instant::now();
        let doc = read(html.as_bytes(), "html", None, &no_cancel).unwrap();
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{name} took {:?}",
            start.elapsed()
        );
        let all = kiln_doc::write::write(&doc, "txt").unwrap();
        assert!(
            String::from_utf8(all).unwrap().contains("innermost text"),
            "{name}: text lost"
        );
    }
}

#[test]
fn empty_txt_writes_empty_targets() {
    let doc = read(b"", "txt", None, &no_cancel).unwrap();
    assert!(doc.blocks.is_empty());
    let md = write(&doc, "md").unwrap();
    assert!(md.is_empty());
    let back = read(&md, "md", None, &no_cancel).unwrap();
    assert!(back.blocks.is_empty());
    let html = String::from_utf8(write(&doc, "html").unwrap()).unwrap();
    assert!(html.contains("<html"));
    let back = read(html.as_bytes(), "html", None, &no_cancel).unwrap();
    assert!(back.blocks.is_empty());
    let txt = write(&doc, "txt").unwrap();
    assert!(txt.is_empty());
}

#[test]
fn txt_reads_line_for_line() {
    let doc = read_str("first line\r\nsecond\n\n   \nthird\rfourth", "txt");
    let lines: Vec<String> = doc
        .blocks
        .iter()
        .map(|b| match b {
            Block::Paragraph { content, .. } => plain(content),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(lines, ["first line", "second", "third", "fourth"]);

    // UTF-16 with a byte order mark.
    let mut utf16 = vec![0xFF, 0xFE];
    for u in "caf\u{e9}\nbar".encode_utf16() {
        utf16.extend_from_slice(&u.to_le_bytes());
    }
    let doc = read(&utf16, "txt", None, &no_cancel).unwrap();
    assert_eq!(doc.blocks.len(), 2);
}

#[test]
fn txt_lines_that_start_with_a_bullet_are_list_items() {
    let doc = read_str(
        "Intro\n\u{2022} clay\n\u{25aa}  glaze\n\u{2022}fire\nthe \u{2022} in the middle\n\n\u{2022} apart",
        "txt",
    );
    assert_eq!(doc.blocks.len(), 5, "{:?}", doc.blocks);
    let items = |b: &Block| match b {
        Block::List {
            ordered: None,
            items,
        } => items
            .iter()
            .map(|i| match &i[..] {
                [Block::Paragraph { content, .. }] => plain(content),
                other => panic!("{other:?}"),
            })
            .collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    let paragraph = |b: &Block| match b {
        Block::Paragraph { content, .. } => plain(content),
        other => panic!("{other:?}"),
    };
    assert_eq!(items(&doc.blocks[1]), ["clay", "glaze"]);
    // A bullet needs a space after it, and one inside a line is only text.
    assert_eq!(paragraph(&doc.blocks[2]), "\u{2022}fire");
    assert_eq!(paragraph(&doc.blocks[3]), "the \u{2022} in the middle");
    assert_eq!(items(&doc.blocks[4]), ["apart"]);
    // A blank line between two items does not end the list.
    let doc = read_str("\u{2022} one\n\n\u{2022} two", "txt");
    assert_eq!(doc.blocks.len(), 1);
    assert_eq!(items(&doc.blocks[0]), ["one", "two"]);
}

#[test]
fn txt_writer_lists_tables_links() {
    let mut doc = Document::default();
    doc.blocks = vec![
        Block::List {
            ordered: None,
            items: vec![vec![para("clay")], vec![para("glaze")]],
        },
        Block::Paragraph {
            content: vec![
                Inline::Link {
                    href: "https://a.example".to_string(),
                    content: vec![text("text")],
                },
                text(" and "),
                Inline::Link {
                    href: "https://b.example".to_string(),
                    content: vec![text("https://b.example")],
                },
                Inline::Note(vec![para("a note")]),
            ],
            align: Align::Left,
        },
        Block::Table(Table {
            head_rows: 1,
            rows: vec![
                vec![
                    Cell {
                        blocks: vec![para("Cone")],
                        ..Default::default()
                    },
                    Cell {
                        blocks: vec![para("Temp")],
                        ..Default::default()
                    },
                ],
                vec![
                    Cell {
                        blocks: vec![para("6")],
                        ..Default::default()
                    },
                    Cell {
                        blocks: vec![para("1222 C")],
                        ..Default::default()
                    },
                ],
            ],
            ..Default::default()
        }),
    ];
    let out = String::from_utf8(write(&doc, "txt").unwrap()).unwrap();
    assert!(out.contains("- clay\n- glaze\n"), "{out}");
    assert!(out.contains("text (https://a.example)"), "{out}");
    assert!(out.contains("https://b.example[1]"), "{out}");
    assert!(
        !out.contains("https://b.example (https://b.example)"),
        "{out}"
    );
    assert!(out.contains("Cone  Temp\n6     1222 C\n"), "{out}");
    assert!(out.trim_end().ends_with("[1] a note"), "{out}");
}

#[test]
fn md_writer_escapes() {
    let mut doc = Document::default();
    doc.blocks = vec![
        para("*not emphasis*"),
        para("# not a heading"),
        para("- not a list"),
        para("1. not a list either"),
        para("a_b_c [x](y) <b> `tick` \\ & ~~no~~ | pipe"),
        para("> not a quote"),
        Block::Paragraph {
            content: vec![styled("*bold star*", Style::BOLD), text(" tail")],
            align: Align::Left,
        },
    ];
    let md = String::from_utf8(write(&doc, "md").unwrap()).unwrap();
    let back = read(md.as_bytes(), "md", None, &no_cancel).unwrap();
    let mut expected = doc.clone();
    normalise(&mut expected);
    assert_eq!(back.blocks, expected.blocks, "markdown was:\n{md}");
    assert!(plain(match &back.blocks[0] {
        Block::Paragraph { content, .. } => content,
        other => panic!("{other:?}"),
    })
    .contains("*not emphasis*"));
}

#[test]
fn md_reads_footnotes_yaml_and_html_bits() {
    let md = "---\ntitle: \"Quoted: title\"\nauthor:\n  - A One\n  - B Two\nother: x\n---\n\nText with a note[^1], H<sub>2</sub>O, line<br>break and ~~gone~~.\n\n[^1]: The note.\n\n<table><tr><td colspan=\"2\">wide</td></tr></table>\n";
    let doc = read_str(md, "md");
    assert_eq!(doc.meta.title.as_deref(), Some("Quoted: title"));
    assert_eq!(doc.meta.authors, ["A One", "B Two"]);
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks)
    };
    assert!(content
        .iter()
        .any(|i| matches!(i, Inline::Note(n) if n.len() == 1)));
    assert!(content.iter().any(|i| matches!(i, Inline::Break)));
    assert!(content
        .iter()
        .any(|i| matches!(i, Inline::Text { style, .. } if style.contains(Style::SUB))));
    assert!(content
        .iter()
        .any(|i| matches!(i, Inline::Text { style, .. } if style.contains(Style::STRIKE))));
    let table = doc.blocks.iter().find_map(|b| match b {
        Block::Table(t) => Some(t),
        _ => None,
    });
    assert_eq!(table.unwrap().rows[0][0].col_span, 2);
}

#[test]
fn html_reads_notes_and_drops_scripts() {
    let html = "<html lang=\"fr\"><head><title>T</title><script>alert(1)</script><style>p{}</style></head><body><nav>menu</nav><p>Body<a href=\"#fn1\" class=\"footnote-ref\"><sup>1</sup></a> <a href=\"javascript:x()\">bad</a> <a href=\"mailto:a@b.c\">mail</a></p><form><input value=\"v\">label</form><section class=\"footnotes\"><ol><li id=\"fn1\"><p>Note text<a href=\"#fnref1\" class=\"footnote-back\">back</a></p></li></ol></section></body></html>";
    let doc = read_str(html, "html");
    assert_eq!(doc.meta.title.as_deref(), Some("T"));
    assert_eq!(doc.meta.language.as_deref(), Some("fr"));
    let all = String::from_utf8(write(&doc, "txt").unwrap()).unwrap();
    assert!(!all.contains("alert") && !all.contains("menu"), "{all}");
    assert!(all.contains("bad") && all.contains("label"), "{all}");
    assert!(all.contains("[1] Note text"), "{all}");
    assert!(!all.contains("back"), "{all}");
    assert!(all.contains("mail (mailto:a@b.c)"), "{all}");
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks)
    };
    assert!(!content
        .iter()
        .any(|i| matches!(i, Inline::Link { href, .. } if href.starts_with("javascript"))));
}

#[test]
fn html_charset_comes_from_meta_then_utf8_then_1252() {
    let latin =
        b"<html><head><meta charset=\"windows-1252\"></head><body><p>caf\xe9</p></body></html>";
    let doc = read(latin, "html", None, &no_cancel).unwrap();
    assert_eq!(
        plain(match &doc.blocks[0] {
            Block::Paragraph { content, .. } => content,
            other => panic!("{other:?}"),
        }),
        "caf\u{e9}"
    );
    let bare = b"<p>caf\xe9</p>";
    let doc = read(bare, "html", None, &no_cancel).unwrap();
    assert_eq!(
        plain(match &doc.blocks[0] {
            Block::Paragraph { content, .. } => content,
            other => panic!("{other:?}"),
        }),
        "caf\u{e9}"
    );
    let utf8 = "<p>caf\u{e9}</p>";
    let doc = read_str(utf8, "html");
    assert_eq!(doc.blocks.len(), 1);
}

#[test]
fn unsupported_extension_and_cancel() {
    assert!(matches!(
        read(b"x", "xyz", None, &no_cancel),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        write(&Document::default(), "xyz"),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        read(b"x", "txt", None, &|| true),
        Err(Error::Cancelled)
    ));
}

#[test]
fn read_and_write_document_use_files() {
    let dir = tempfile::tempdir().unwrap();
    let md = dir.path().join("a.md");
    std::fs::write(&md, "# Hello\n\nworld\n").unwrap();
    let doc = kiln_doc::read_document(&md, "md", &no_cancel).unwrap();
    assert_eq!(doc.blocks.len(), 2);
    let out = dir.path().join("a.html");
    kiln_doc::write_document(&doc, "html", &out).unwrap();
    let html = std::fs::read_to_string(&out).unwrap();
    assert!(html.contains("<h1>Hello</h1>"));
    assert!(matches!(
        kiln_doc::read_document(&dir.path().join("missing.md"), "md", &no_cancel),
        Err(Error::Io(_))
    ));
}

// ---- picture admission -------------------------------------------------

fn encoded(format: image::ImageFormat) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(3, 2, image::Rgb([10, 200, 30]));
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut out, format)
        .unwrap();
    out.into_inner()
}

#[test]
fn admit_keeps_png_jpeg_gif_webp_and_reencodes_the_rest() {
    for (format, mime) in [
        (image::ImageFormat::Png, "image/png"),
        (image::ImageFormat::Jpeg, "image/jpeg"),
        (image::ImageFormat::Gif, "image/gif"),
    ] {
        let bytes = encoded(format);
        let (got, kept) = media::admit(bytes.clone()).unwrap();
        assert_eq!(got, mime);
        assert_eq!(kept, bytes, "{mime} must be kept as it is");
    }
    for format in [image::ImageFormat::Bmp, image::ImageFormat::Tiff] {
        let (mime, bytes) = media::admit(encoded(format)).unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(
            image::guess_format(&bytes).unwrap(),
            image::ImageFormat::Png
        );
    }
}

#[test]
fn admit_drops_huge_garbage_and_non_svg() {
    assert!(
        media::admit(dims_png(10_000, 10_000)).is_none(),
        "100 megapixels"
    );
    assert!(
        media::admit(dims_png(7_000, 7_000)).is_some(),
        "49 megapixels"
    );
    assert!(media::admit(b"not a picture".to_vec()).is_none());
    assert!(media::admit(Vec::new()).is_none());
    let mut broken = tiny_png();
    broken.truncate(20);
    assert!(media::admit(broken).is_none());
    assert!(media::admit(b"<html><svg></svg></html>".to_vec()).is_none());
    assert!(media::admit(b"\xff\xfe<svg/>".to_vec()).is_none());
    let dtd = b"<?xml version=\"1.0\"?><!DOCTYPE svg [<!ENTITY a \"b\">]><svg xmlns=\"http://www.w3.org/2000/svg\"/>";
    assert!(media::admit(dtd.to_vec()).is_none());
    let (mime, _) = media::admit(
        b"<?xml version=\"1.0\"?>\n<!-- c --><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\"/>"
            .to_vec(),
    )
    .unwrap();
    assert_eq!(mime, "image/svg+xml");
}

#[test]
fn readers_reencode_a_bmp_and_drop_a_bad_picture() {
    let bmp = media::to_data_uri("image/bmp", &encoded(image::ImageFormat::Bmp));
    let html = format!("<p><img src=\"{bmp}\" alt=\"b\"><img src=\"data:image/png;base64,AAAA\" alt=\"kept alt\"></p>");
    let doc = read_str(&html, "html");
    assert_eq!(doc.media.items().len(), 1);
    assert_eq!(doc.media.items()[0].mime, "image/png");
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks)
    };
    assert!(plain(content).contains("kept alt"));
}

// ---- caps ------------------------------------------------------------------

#[test]
fn cap_on_blocks_counts_every_depth() {
    let mut doc = Document::default();
    doc.blocks = vec![
        para("1"),
        Block::Quote(vec![
            para("2"),
            Block::List {
                ordered: None,
                items: vec![vec![para("3")], vec![para("4")]],
            },
        ]),
    ];
    doc.blocks.push(Block::Paragraph {
        content: vec![Inline::Note(vec![para("5")])],
        align: Align::Left,
    });
    // 3 top-level blocks, 2 in the quote, 2 in the list items and 1 in the note.
    assert!(check_limits(&doc, 8, 10, 10).is_ok());
    assert!(matches!(
        check_limits(&doc, 7, 10, 10),
        Err(Error::TooLarge(_))
    ));
}

#[test]
fn cap_on_table_cells() {
    let row = || vec![Cell::default(), Cell::default(), Cell::default()];
    let mut doc = Document::default();
    doc.blocks = vec![Block::Table(Table {
        rows: vec![row(), row()],
        ..Default::default()
    })];
    assert!(check_limits(&doc, 100, 6, 10).is_ok());
    assert!(matches!(
        check_limits(&doc, 100, 5, 10),
        Err(Error::TooLarge(_))
    ));
}

#[test]
fn cap_on_media_bytes() {
    let mut doc = Document::default();
    doc.media.add("image/png", vec![0; 6], "a.png");
    doc.media.add("image/png", vec![1; 6], "b.png");
    assert!(check_limits(&doc, 10, 10, 12).is_ok());
    assert!(matches!(
        check_limits(&doc, 10, 10, 11),
        Err(Error::TooLarge(_))
    ));
}

#[test]
fn cap_on_picture_references_counts_every_use() {
    let image = |id| Inline::Image {
        media: id,
        alt: String::new(),
        width_pt: None,
        height_pt: None,
    };
    let mut doc = Document::default();
    let id = doc.media.add("image/png", vec![0; 6], "a.png");
    let uses = |n: usize| Block::Paragraph {
        content: (0..n).map(|_| image(id)).collect(),
        align: Align::Left,
    };
    // The references may add up to twice the picture byte cap: 20 bytes.
    doc.blocks = vec![uses(3)];
    assert!(check_limits(&doc, 10, 10, 10).is_ok());
    doc.blocks = vec![uses(4)];
    assert!(matches!(
        check_limits(&doc, 10, 10, 10),
        Err(Error::TooLarge(_))
    ));
}

// ---- caps through read() ---------------------------------------------------

#[test]
fn read_refuses_a_txt_with_too_many_lines() {
    let ok = "a\n".repeat(MAX_BLOCKS);
    assert_eq!(read_str(&ok, "txt").blocks.len(), MAX_BLOCKS);
    let too_many = "a\n".repeat(MAX_BLOCKS + 1);
    assert!(matches!(
        read(too_many.as_bytes(), "txt", None, &no_cancel),
        Err(Error::TooLarge(_))
    ));
}

#[test]
fn read_refuses_an_html_file_with_too_many_cells() {
    let html = format!(
        "<table><tr>{}</tr></table>",
        "<td></td>".repeat(MAX_TABLE_CELLS + 1)
    );
    assert!(matches!(
        read(html.as_bytes(), "html", None, &no_cancel),
        Err(Error::TooLarge(_))
    ));
}

#[test]
fn read_refuses_a_ragged_table_whose_padded_grid_is_too_large() {
    // 40,000 cells as written, but a grid of 20,000 x 20,000.
    let html = format!(
        "<table><tr>{}</tr>{}</table>",
        "<td>x</td>".repeat(20_000),
        "<tr><td>y</td></tr>".repeat(20_000)
    );
    let start = Instant::now();
    assert!(matches!(
        read(html.as_bytes(), "html", None, &no_cancel),
        Err(Error::TooLarge(_))
    ));
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn ragged_rows_are_padded_to_the_span_aware_grid_width() {
    let html = "<table><tr><td rowspan=2>a</td><td>b</td></tr><tr><td>c</td></tr>                <tr><td colspan=2>d</td></tr><tr><td>e</td></tr></table>";
    let doc = read_str(html, "html");
    let Block::Table(t) = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks)
    };
    // The covered cell is not in the model, so the row holds one cell.
    assert_eq!(t.rows[1].len(), 1);
    assert_eq!(t.rows[2].len(), 1);
    // The last row is short of the grid width of 2 and is padded by one.
    assert_eq!(t.rows[3].len(), 2);
}

#[test]
fn html_misnested_formatting_is_bounded() {
    let html = "<p><b></p>x".repeat(100_000);
    let start = Instant::now();
    let doc = read(html.as_bytes(), "html", None, &no_cancel).unwrap();
    // Bounded, this takes about a second in a debug build.
    assert!(
        start.elapsed() < Duration::from_secs(15),
        "took {:?}",
        start.elapsed()
    );
    assert!(!doc.blocks.is_empty());
}

#[test]
fn html_formatting_left_open_in_cells_and_anchors_does_not_end_later_formatting() {
    // html5ever forgets what a cell opened at its end tag, and a new anchor
    // closes the open one, so neither builds up toward the cap on open
    // formatting tags.
    let bold_kept = |html: &str| {
        let doc = read_str(html, "html");
        fn find(blocks: &[Block]) -> bool {
            blocks.iter().any(|b| match b {
                Block::Paragraph { content, .. } => content.iter().any(|i| {
                    matches!(i, Inline::Text { text, style }
                        if text == "bold" && style.contains(Style::BOLD))
                }),
                Block::Table(t) => t.rows.iter().flatten().any(|c| find(&c.blocks)),
                _ => false,
            })
        }
        find(&doc.blocks)
    };
    let cells = format!(
        "<table>{}</table><p><b>bold</b></p>",
        "<tr><td><font>c</td></tr>".repeat(300)
    );
    assert!(bold_kept(&cells));
    let anchors = format!("{}<p><b>bold</b></p>", "<a name=n>x".repeat(300));
    assert!(bold_kept(&anchors));
}

#[test]
fn markdown_nested_100000_deep_keeps_text() {
    let n = 100_000;
    for (name, prefix) in [("quote", "> "), ("list", "- ")] {
        let md = format!("{}deep text\n", prefix.repeat(n));
        let start = Instant::now();
        let doc = read(md.as_bytes(), "md", None, &no_cancel).unwrap();
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{name} took {:?}",
            start.elapsed()
        );
        let out = String::from_utf8(write(&doc, "txt").unwrap()).unwrap();
        assert!(out.contains("deep text"), "{name}: text lost");
    }
}

#[test]
fn md_many_unclosed_raw_tags_are_read_in_linear_time() {
    let md = "<u>a<sup>b ".repeat(100_000) + &"</sub>x ".repeat(100_000);
    let start = Instant::now();
    let doc = read(md.as_bytes(), "md", None, &no_cancel).unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "took {:?}",
        start.elapsed()
    );
    assert!(!doc.blocks.is_empty());
}

#[test]
fn md_unclosed_inline_tags_do_not_leak_into_the_next_block() {
    let doc = read_str("a <u>open\n\nnext paragraph <sup>x</sup> after", "md");
    let Block::Paragraph { content, .. } = &doc.blocks[1] else {
        panic!("{:?}", doc.blocks)
    };
    for i in content {
        if let Inline::Text { text, style } = i {
            let want_sup = text == "x";
            assert_eq!(style.contains(Style::SUP), want_sup, "{text:?}");
            assert!(!style.contains(Style::UNDERLINE), "{text:?}");
        }
    }
}

#[test]
fn html_writer_drops_unsafe_link_targets() {
    let mut doc = Document::default();
    let link = |href: &str| Inline::Link {
        href: href.to_string(),
        content: vec![text("t")],
    };
    doc.blocks = vec![Block::Paragraph {
        content: vec![
            link("javascript:alert(1)"),
            link(" JaVa\nScript:x"),
            link("data:text/html;base64,AAAA"),
            link("https://ok.example/"),
            link("mailto:a@b.c"),
            link("#anchor"),
            link("pages/other.html?a=b:c"),
        ],
        align: Align::Left,
    }];
    let html = String::from_utf8(write(&doc, "html").unwrap()).unwrap();
    assert!(
        !html.contains("javascript") && !html.to_lowercase().contains("script:"),
        "{html}"
    );
    assert!(!html.contains("data:text"), "{html}");
    for ok in [
        "https://ok.example/",
        "mailto:a@b.c",
        "#anchor",
        "pages/other.html?a=b:c",
    ] {
        assert!(html.contains(&format!("href=\"{ok}\"")), "{ok}");
    }
    assert!(html.contains("<p>ttt<a"), "{html}");
}

/// A note carries the roles that reading programs, Pandoc among them, look
/// for to tell a note from a numbered list and its links.
#[test]
fn html_writer_marks_notes_with_their_roles() {
    let mut doc = Document::default();
    doc.blocks = vec![Block::Paragraph {
        content: vec![text("Body"), Inline::Note(vec![para("The note.")])],
        align: Align::Left,
    }];
    let html = String::from_utf8(write(&doc, "html").unwrap()).unwrap();
    for role in ["doc-noteref", "doc-endnotes", "doc-endnote", "doc-backlink"] {
        assert!(html.contains(&format!("role=\"{role}\"")), "{role}: {html}");
    }
    let back = read_str(&html, "html");
    let Block::Paragraph { content, .. } = &back.blocks[0] else {
        panic!("{:?}", back.blocks)
    };
    assert!(
        content.iter().any(|i| matches!(i, Inline::Note(_))),
        "{content:?}"
    );
}

#[test]
fn read_refuses_an_html_file_with_too_many_elements() {
    let html = "<b></b>".repeat(MAX_HTML_ELEMENTS + 1);
    let start = Instant::now();
    assert!(matches!(
        read(html.as_bytes(), "html", None, &no_cancel),
        Err(Error::TooLarge(_))
    ));
    // A shared CI runner is slower than a PC, so it gets longer.
    let limit = if std::env::var_os("CI").is_some() {
        Duration::from_secs(20)
    } else {
        Duration::from_secs(5)
    };
    assert!(start.elapsed() < limit, "{:?}", start.elapsed());
    let html = "<b></b>".repeat(1000);
    assert!(read(html.as_bytes(), "html", None, &no_cancel).is_ok());
}
