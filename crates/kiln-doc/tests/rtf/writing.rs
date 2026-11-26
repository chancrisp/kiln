//! The RTF writer.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::common::{everything, para, text, tiny_png};
use super::{fixture, plain, read_rtf};
use kiln_doc::model::{Align, Block, Cell, Document, Inline, Table};
use kiln_doc::write::docx::paper_for_locale;
use kiln_doc::write::write;

// -- the writer ----------------------------------------------------------

fn written(doc: &Document) -> String {
    String::from_utf8(write(doc, "rtf").unwrap()).expect("RTF is ASCII")
}

#[test]
fn written_rtf_is_ascii_with_a_code_page_and_escapes() {
    let mut doc = Document::default();
    doc.blocks = vec![Block::Paragraph {
        content: vec![text(
            "caf\u{e9} \u{1f600} \u{4e2d} {braces} back\\slash\ttab",
        )],
        align: Align::Left,
    }];
    let out = written(&doc);
    assert!(out.starts_with("{\\rtf1\\ansi\\ansicpg1252"), "{out}");
    assert!(out.is_ascii());
    assert!(out.contains("caf\\u233?"), "{out}");
    // A character outside the BMP is two UTF-16 units, as two \u escapes.
    assert!(out.contains("\\u-10179?\\u-8704?"), "{out}");
    assert!(out.contains("\\u20013?"), "{out}");
    assert!(out.contains("\\{braces\\}") && out.contains("back\\\\slash\\tab "));
    let back = read_rtf(out.as_bytes());
    assert_eq!(back.blocks, doc.blocks);
}

#[test]
fn rows_without_cells_are_not_written_and_every_row_has_a_cell() {
    let cell = |s: &str| Cell {
        blocks: if s.is_empty() { vec![] } else { vec![para(s)] },
        ..Default::default()
    };
    let table = |rows: Vec<Vec<Cell>>| {
        let mut doc = Document::default();
        doc.blocks = vec![
            para("before"),
            Block::Table(Table {
                rows,
                ..Default::default()
            }),
            para("after"),
        ];
        doc
    };
    let out = written(&table(vec![vec![], vec![cell("x")], vec![]]));
    assert_eq!(out.matches("\\trowd").count(), 1, "{out}");
    assert_eq!(out.matches("\\row").count(), 1);
    let out = written(&table(vec![vec![], vec![]]));
    assert!(!out.contains("\\trowd"), "{out}");
    let out = written(&table(vec![]));
    assert!(!out.contains("\\trowd"));
    let back = read_rtf(written(&table(vec![vec![cell("")], vec![cell("")]])).as_bytes());
    let Block::Table(t) = &back.blocks[1] else {
        panic!("{:?}", back.blocks)
    };
    assert_eq!(t.rows.len(), 2);
    assert_eq!(t.rows[0].len(), 1);
}

#[test]
fn pictures_are_written_as_png_or_jpeg_and_svg_keeps_its_alt_text() {
    let mut doc = Document::default();
    let png = doc.media.add("image/png", tiny_png(), "a.png");
    let jpg = doc.media.add("image/jpeg", fixture("sample.jpg"), "b.jpg");
    let gif = doc.media.add("image/gif", fixture("sample.gif"), "c.gif");
    let webp = doc
        .media
        .add("image/webp", fixture("sample.webp"), "d.webp");
    let svg = doc
        .media
        .add("image/svg+xml", fixture("sample.svg"), "e.svg");
    let image = |media, alt: &str| Inline::Image {
        media,
        alt: alt.to_string(),
        width_pt: Some(40.0),
        height_pt: Some(20.0),
    };
    doc.blocks = vec![Block::Paragraph {
        content: vec![
            image(png, "p"),
            image(jpg, "j"),
            image(gif, "g"),
            image(webp, "w"),
            image(svg, "vector picture"),
        ],
        align: Align::Left,
    }];
    let out = written(&doc);
    assert_eq!(out.matches("\\pngblip").count(), 3, "{out}");
    assert_eq!(out.matches("\\jpegblip").count(), 1);
    assert!(out.contains("\\picwgoal800\\pichgoal400"));
    assert!(!out.contains("<svg") && out.contains("vector picture"));
    let back = read_rtf(out.as_bytes());
    let mimes: Vec<&str> = back.media.items().iter().map(|i| i.mime.as_str()).collect();
    assert_eq!(mimes, ["image/png", "image/jpeg", "image/png", "image/png"]);
    let Block::Paragraph { content, .. } = &back.blocks[0] else {
        panic!()
    };
    assert_eq!(
        content
            .iter()
            .filter(|i| matches!(i, Inline::Image { .. }))
            .count(),
        4
    );
    assert!(plain(content).ends_with("vector picture"));
}

#[test]
fn unsafe_links_are_written_as_plain_text() {
    let mut doc = Document::default();
    doc.blocks = vec![Block::Paragraph {
        content: vec![
            Inline::Link {
                href: "javascript:alert(1)".to_string(),
                content: vec![text("bad")],
            },
            Inline::Link {
                href: "https://a.example/\"q\"".to_string(),
                content: vec![text("good")],
            },
        ],
        align: Align::Left,
    }];
    let out = written(&doc);
    assert!(!out.contains("javascript"), "{out}");
    assert_eq!(out.matches("HYPERLINK").count(), 1);
    let back = read_rtf(out.as_bytes());
    assert_eq!(
        plain(&match &back.blocks[0] {
            Block::Paragraph { content, .. } => content.clone(),
            _ => panic!(),
        }),
        "badgood"
    );
}

#[test]
fn page_setup_comes_from_the_document_or_the_locale() {
    let mut doc = Document::default();
    doc.blocks = vec![para("x")];
    doc.page = Some(kiln_doc::PageSetup {
        width_pt: 300.0,
        height_pt: 400.0,
        margins_pt: [10.0, 20.0, 30.0, 40.0],
    });
    let out = written(&doc);
    for want in [
        "\\paperw6000",
        "\\paperh8000",
        "\\margl800",
        "\\margr400",
        "\\margt200",
        "\\margb600",
    ] {
        assert!(out.contains(want), "{want}: {out}");
    }
    doc.page = None;
    let back = read_rtf(&write(&doc, "rtf").unwrap());
    assert_eq!(back.page.unwrap(), paper_for_locale());
}

#[test]
fn headings_have_outline_levels_and_lists_have_tables() {
    let out = written(&everything());
    assert!(out.contains("\\outlinelevel0") && out.contains("\\outlinelevel2"));
    assert!(out.contains("{\\*\\listtable") && out.contains("{\\*\\listoverridetable"));
    assert!(out.contains("heading 1;") && out.contains("heading 6;"));
    assert!(out.contains("\\trowd") && out.contains("\\clmgf") && out.contains("\\trhdr"));
    assert!(out.contains("HYPERLINK \"https://a.example/page\""));
    assert!(out.contains("\\footnote"));
    assert!(out.contains("\\creatim\\yr2026\\mo11\\dy14"));
}

// -- LibreOffice ---------------------------------------------------------

fn soffice() -> Option<PathBuf> {
    let path = PathBuf::from(r"C:\Program Files\LibreOffice\program\soffice.com");
    path.is_file().then_some(path)
}

/// Converts `rtf` to text with LibreOffice, headless, and returns the text.
fn libreoffice_text(soffice: &PathBuf, dir: &std::path::Path, name: &str, rtf: &[u8]) -> String {
    use std::process::{Command, Stdio};
    let input = dir.join(format!("{name}.rtf"));
    std::fs::write(&input, rtf).unwrap();
    let out_dir = dir.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let profile = dir.join("profile").to_string_lossy().replace('\\', "/");
    let mut cmd = Command::new(soffice);
    cmd.args(["--headless", "--norestore", "--nologo"])
        .arg(format!("-env:UserInstallation=file:///{profile}"))
        .args(["--convert-to", "txt:Text (encoded):UTF8", "--outdir"])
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
    let bytes = std::fs::read(out_dir.join(format!("{name}.txt"))).unwrap();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn written_rtf_reads_in_libreoffice() {
    let Some(soffice) = soffice() else {
        eprintln!("skipped: LibreOffice was not found");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let text = libreoffice_text(
        &soffice,
        dir.path(),
        "everything",
        &write(&everything(), "rtf").unwrap(),
    );
    assert!(text.contains("glaze"), "{text}");
    assert!(text.contains("spanning both columns"), "{text}");
    // The text export leaves out the notes themselves; it keeps their marks.
    assert!(text.contains("and a note1"), "{text}");
    assert!(
        text.contains("See the link now") && text.contains("fn main()"),
        "{text}"
    );
    assert!(
        text.contains("3. three") && text.contains("Name\tQty"),
        "{text}"
    );
}
