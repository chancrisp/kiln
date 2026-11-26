//! The ODT writer, and what a written file reads back as.

use super::*;
use crate::common::{everything, para, text, tiny_png};
use kiln_doc::model::{Align, Cell, NumStyle, Ordered, Table};
use kiln_doc::normalise::normalise;
use kiln_doc::write::docx::paper_for_locale;
use kiln_doc::write::write;
use kiln_doc::zipped::Archive;

/// What the ODT writer cannot carry: the language of a code block.
fn degrade_for_odt(blocks: &mut [Block]) {
    for block in blocks.iter_mut() {
        match block {
            Block::Code { lang, .. } => *lang = None,
            Block::List { items, .. } => items.iter_mut().for_each(|i| degrade_for_odt(i)),
            Block::Quote(inner) => degrade_for_odt(inner),
            _ => {}
        }
    }
}

#[test]
fn round_trip_odt() {
    let source = everything();
    let bytes = write(&source, "odt").unwrap();
    let back = read_odt(&bytes);
    let mut expected = everything();
    degrade_for_odt(&mut expected.blocks);
    normalise(&mut expected);
    assert_eq!(back.blocks, expected.blocks);
    assert_eq!(back.media, expected.media);
    assert_eq!(back.meta, expected.meta);
    assert_eq!(back.page, expected.page);
    // The same model gives the same bytes.
    assert_eq!(bytes, write(&source, "odt").unwrap());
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
    let back = read_odt(&write(&doc, "odt").unwrap());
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

#[test]
fn spaces_tabs_and_line_ends_survive_a_round_trip() {
    let mut doc = Document::default();
    doc.blocks = vec![
        para("  led by two,  doubled,\tand tabbed "),
        para("one\ntwo"),
        Block::Code {
            text: "    indented\n\n  again".to_string(),
            lang: None,
        },
    ];
    let back = read_odt(&write(&doc, "odt").unwrap());
    // A newline in a paragraph is a line break.
    assert_eq!(back.blocks[0], para("  led by two,  doubled,\tand tabbed "));
    assert_eq!(
        back.blocks[1],
        Block::Paragraph {
            content: vec![text("one"), Inline::Break, text("two")],
            align: Align::Left
        }
    );
    assert_eq!(back.blocks[2], doc.blocks[2]);
}

#[test]
fn mimetype_is_first_and_stored() {
    let bytes = write(&everything(), "odt").unwrap();
    let expected = b"mimetypeapplication/vnd.oasis.opendocument.text";
    assert_eq!(&bytes[30..30 + expected.len()], expected);
    // Stored: the method field of the first local header is 0.
    assert_eq!(&bytes[8..10], &[0, 0]);
    let mut zip = Archive::open(&bytes).unwrap();
    assert_eq!(zip.names()[0], "mimetype");
    assert_eq!(
        zip.read("mimetype").unwrap().unwrap(),
        b"application/vnd.oasis.opendocument.text"
    );
}

#[test]
fn written_odt_is_version_1_3_with_pictures_in_a_folder() {
    let bytes = write(&everything(), "odt").unwrap();
    let mut zip = Archive::open(&bytes).unwrap();
    for part in ["content.xml", "styles.xml", "meta.xml"] {
        let xml = String::from_utf8(zip.read(part).unwrap().unwrap()).unwrap();
        assert!(xml.contains(r#"office:version="1.3""#), "{part}");
    }
    let manifest = String::from_utf8(zip.read("META-INF/manifest.xml").unwrap().unwrap()).unwrap();
    assert!(manifest.contains(r#"manifest:version="1.3""#));
    assert!(manifest.contains("Pictures/image1.png"));
    assert!(zip.read("Pictures/image1.png").unwrap().is_some());
    let content = String::from_utf8(zip.read("content.xml").unwrap().unwrap()).unwrap();
    assert!(content.contains(r#"xlink:href="Pictures/image1.png""#));
    // Notes carry their citation, and headings their outline level.
    assert!(content.contains("<text:note-citation>1</text:note-citation>"));
    assert!(content.contains(r#"text:outline-level="3""#));
    let styles = String::from_utf8(zip.read("styles.xml").unwrap().unwrap()).unwrap();
    for n in 1..=6 {
        assert!(styles.contains(&format!(r#"style:default-outline-level="{n}""#)));
    }
}

fn table_of(rows: usize, cols: usize) -> Document {
    let mut doc = Document::default();
    doc.blocks = vec![
        para("before"),
        Block::Table(Table {
            look: None,
            caption: Vec::new(),
            head_rows: 0,
            rows: (0..rows)
                .map(|_| (0..cols).map(|_| Cell::default()).collect())
                .collect(),
            widths: Vec::new(),
        }),
    ];
    doc
}

fn content_xml(doc: &Document) -> String {
    let bytes = write(doc, "odt").unwrap();
    let mut zip = Archive::open(&bytes).unwrap();
    String::from_utf8(zip.read("content.xml").unwrap().unwrap()).unwrap()
}

#[test]
fn tables_with_every_cell_empty_keep_a_cell_in_every_row() {
    for (rows, cols) in [(1, 1), (3, 3), (2, 5)] {
        let xml = content_xml(&table_of(rows, cols));
        assert_eq!(xml.matches("<table:table-row>").count(), rows);
        assert_eq!(
            xml.matches("<table:table-column ").count(),
            cols,
            "{rows}x{cols}"
        );
        assert_eq!(
            xml.matches("<table:table-cell ").count(),
            rows * cols,
            "{rows}x{cols}"
        );
        // Every row holds a cell, and every cell holds a paragraph.
        for row in xml.split("<table:table-row>").skip(1) {
            let row = &row[..row.find("</table:table-row>").unwrap()];
            assert!(row.contains("<table:table-cell "));
        }
        assert_eq!(
            xml.matches("<text:p text:style-name=\"Table_20_Contents\"/></table:table-cell>")
                .count(),
            rows * cols
        );
    }
}

#[test]
fn a_table_with_no_rows_is_not_written() {
    let xml = content_xml(&table_of(0, 0));
    assert!(!xml.contains("<table:table "));
    let back = read_odt(&write(&table_of(0, 0), "odt").unwrap());
    assert_eq!(blocks_text(&back.blocks), "before|");
}

#[test]
fn spans_write_covered_cells_and_the_right_column_count() {
    let mut doc = Document::default();
    let cell = |s: &str, c: u32, r: u32| Cell {
        blocks: vec![para(s)],
        col_span: c,
        row_span: r,
        align: Align::Left,
    };
    doc.blocks = vec![Block::Table(Table {
        look: None,
        caption: Vec::new(),
        head_rows: 1,
        rows: vec![
            vec![cell("a", 2, 2), cell("b", 1, 1)],
            vec![cell("c", 1, 1)],
        ],
        widths: Vec::new(),
    })];
    let xml = content_xml(&doc);
    assert_eq!(xml.matches("<table:table-column ").count(), 3);
    // Row one: the spanning cell, its covered partner and "b". Row two: two
    // covered cells under the first, and "c".
    assert_eq!(xml.matches("<table:covered-table-cell/>").count(), 3);
    assert!(xml.contains(r#"table:number-columns-spanned="2" table:number-rows-spanned="2""#));
    assert_eq!(xml.matches("<table:table-header-rows>").count(), 1);
}

#[test]
fn the_writer_drops_unsafe_links_and_svg_and_keeps_alt_text() {
    let mut doc = Document::default();
    let svg = doc.media.add(
        "image/svg+xml",
        b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec(),
        "a.svg",
    );
    doc.blocks = vec![Block::Paragraph {
        content: vec![
            Inline::Link {
                href: "javascript:alert(1)".to_string(),
                content: vec![text("script link")],
            },
            Inline::Link {
                href: "file:///c:/secret".to_string(),
                content: vec![text("file link")],
            },
            Inline::Link {
                href: "https://ok.example/?a=1&b=<2>".to_string(),
                content: vec![text("ok link")],
            },
            Inline::Image {
                media: svg,
                alt: "vector alt".to_string(),
                width_pt: None,
                height_pt: None,
            },
            text("bad \u{1}char"),
        ],
        align: Align::Left,
    }];
    let xml = content_xml(&doc);
    assert!(!xml.contains("javascript:") && !xml.contains("file:///"));
    assert!(xml.contains("script link") && xml.contains("file link") && xml.contains("vector alt"));
    assert!(xml.contains("https://ok.example/?a=1&amp;b=&lt;2&gt;"));
    assert!(!xml.contains("<draw:frame") && !xml.contains('\u{1}'));
    let back = read_odt(&write(&doc, "odt").unwrap());
    assert_eq!(
        blocks_text(&back.blocks),
        "script linkfile linkok linkvector altbad char|"
    );
}

#[test]
fn an_unsized_picture_is_sized_from_its_pixels_within_the_text_width() {
    let mut doc = Document::default();
    let id = doc.media.add("image/png", tiny_png(), "image1.png");
    let big = image::RgbaImage::from_pixel(2000, 1000, image::Rgba([1, 2, 3, 255]));
    let mut png = std::io::Cursor::new(Vec::new());
    big.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let big_id = doc.media.add("image/png", png.into_inner(), "image2.png");
    let image = |media| Inline::Image {
        media,
        alt: String::new(),
        width_pt: None,
        height_pt: None,
    };
    doc.blocks = vec![Block::Paragraph {
        content: vec![image(id), image(big_id)],
        align: Align::Left,
    }];
    let back = read_odt(&write(&doc, "odt").unwrap());
    let Block::Paragraph { content, .. } = &back.blocks[0] else {
        panic!()
    };
    let sizes: Vec<(f32, f32)> = content
        .iter()
        .map(|i| match i {
            Inline::Image {
                width_pt: Some(w),
                height_pt: Some(h),
                ..
            } => (*w, *h),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(sizes[0], (1.5, 1.5));
    // 2000 px is wider than the text, so it is scaled to the text width.
    let text_width = paper_for_locale().width_pt - 144.0;
    assert!((sizes[1].0 - text_width).abs() < 0.01);
    assert!((sizes[1].1 - text_width / 2.0).abs() < 0.01);
}

#[test]
fn paper_follows_the_locale_with_72_point_margins() {
    let mut doc = Document::default();
    doc.blocks = vec![para("x")];
    let back = read_odt(&write(&doc, "odt").unwrap());
    let page = back.page.expect("a page");
    assert_eq!(page.margins_pt, [72.0; 4]);
    let want = paper_for_locale();
    assert_eq!(page, want);
}

fn pandoc() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "pandoc.exe"
    } else {
        "pandoc"
    };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("Pandoc"));
    }
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}

#[test]
fn written_odt_opens_in_pandoc() {
    let Some(pandoc) = pandoc() else {
        eprintln!("skipped: pandoc was not found");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("everything.odt");
    std::fs::write(&file, write(&everything(), "odt").unwrap()).unwrap();
    let mut cmd = std::process::Command::new(pandoc);
    cmd.args(["-f", "odt", "-t", "plain"]).arg(&file);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window.
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("glaze"), "{text}");
    assert!(text.contains("The note text."), "{text}");
    assert!(text.contains("spanning both columns"), "{text}");
}

fn soffice() -> Option<PathBuf> {
    let path = PathBuf::from(r"C:\Program Files\LibreOffice\program\soffice.com");
    path.is_file().then_some(path)
}

/// Converts `odt` to a PDF with LibreOffice, headless, and returns the PDF.
fn libreoffice_pdf(soffice: &PathBuf, dir: &std::path::Path, name: &str, odt: &[u8]) -> Vec<u8> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let input = dir.join(format!("{name}.odt"));
    std::fs::write(&input, odt).unwrap();
    let out_dir = dir.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let profile = dir.join("profile").to_string_lossy().replace('\\', "/");
    let mut cmd = Command::new(soffice);
    cmd.args(["--headless", "--norestore", "--nologo"])
        .arg(format!("-env:UserInstallation=file:///{profile}"))
        .args(["--convert-to", "pdf", "--outdir"])
        .arg(&out_dir)
        .arg(&input)
        .env("SAL_DISABLE_DEFAULTPRINTER", "1")
        .env("SAL_DISABLE_PRINTERLIST", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window.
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
            panic!("LibreOffice did not finish converting {name}");
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    assert!(status.success(), "LibreOffice failed on {name}: {status}");
    std::fs::read(out_dir.join(format!("{name}.pdf"))).unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[test]
fn written_odt_converts_to_pdf_in_libreoffice() {
    let Some(soffice) = soffice() else {
        eprintln!("skipped: LibreOffice was not found");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    for (name, doc) in [
        ("everything", everything()),
        ("empty-table", table_of(3, 3)),
        ("no-row-table", table_of(0, 0)),
    ] {
        let pdf = libreoffice_pdf(&soffice, dir.path(), name, &write(&doc, "odt").unwrap());
        assert!(pdf.starts_with(b"%PDF"), "{name}");
    }
}
