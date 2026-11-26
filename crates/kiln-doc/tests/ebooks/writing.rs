//! Tests of the EPUB writer.

use super::*;
use kiln_doc::normalise::normalise;
use kiln_doc::write::write;
use std::io::{Cursor, Read};

// ---- EPUB: writing ----

fn zip_entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut e = zip.by_index(i).unwrap();
            let mut data = Vec::new();
            e.read_to_end(&mut data).unwrap();
            (e.name().to_string(), data)
        })
        .collect()
}

fn entry_text(entries: &[(String, Vec<u8>)], name: &str) -> String {
    let (_, data) = entries.iter().find(|(n, _)| n == name).unwrap_or_else(|| {
        panic!(
            "no {name} in {:?}",
            entries.iter().map(|e| &e.0).collect::<Vec<_>>()
        )
    });
    String::from_utf8(data.clone()).unwrap()
}

fn opf_path(entries: &[(String, Vec<u8>)]) -> String {
    let container = entry_text(entries, "META-INF/container.xml");
    let xml = roxmltree::Document::parse(&container).unwrap();
    xml.descendants()
        .find(|n| n.tag_name().name() == "rootfile")
        .and_then(|n| n.attribute("full-path"))
        .unwrap()
        .to_string()
}

fn heading(level: u8, s: &str) -> Block {
    Block::Heading {
        level,
        content: vec![text(s)],
        id: None,
    }
}

#[test]
fn round_trip_epub() {
    let source = everything();
    let bytes = write(&source, "epub").unwrap();
    let back = read_ext(&bytes, "epub");
    let mut expected = everything();
    expected.page = None;
    normalise(&mut expected);
    assert_eq!(back.blocks, expected.blocks);
    assert_eq!(back.media, expected.media);
    assert_eq!(back.meta, expected.meta);
    // The same model gives the same bytes.
    assert_eq!(bytes, write(&source, "epub").unwrap());
}

#[test]
fn round_trip_keeps_chapters_ids_notes_and_links_between_chapters() {
    let mut doc = Document::default();
    doc.meta.title = Some("Alpha".to_string());
    doc.blocks = vec![
        Block::Heading {
            level: 1,
            content: vec![text("Alpha")],
            id: Some("alpha".to_string()),
        },
        Block::Paragraph {
            content: vec![
                text("one"),
                Inline::Note(vec![para("first note")]),
                text(" and "),
                Inline::Link {
                    href: "#beta".to_string(),
                    content: vec![text("to beta")],
                },
            ],
            align: Align::Left,
        },
        Block::Heading {
            level: 1,
            content: vec![text("Beta")],
            id: Some("beta".to_string()),
        },
        Block::Paragraph {
            content: vec![
                text("two"),
                Inline::Note(vec![para("second note")]),
                text(" and "),
                Inline::Link {
                    href: "#alpha".to_string(),
                    content: vec![text("to alpha")],
                },
            ],
            align: Align::Left,
        },
    ];
    let bytes = write(&doc, "epub").unwrap();
    let back = read_ext(&bytes, "epub");
    let mut expected = doc.clone();
    // The boundary between the chapters reads as a page break.
    expected.blocks.insert(2, Block::PageBreak);
    // The title is the first heading's text, so no title page is added.
    assert_eq!(back.blocks, expected.blocks);
    assert_eq!(back.meta.title.as_deref(), Some("Alpha"));
}

#[test]
fn written_epub_is_valid() {
    let mut doc = everything();
    doc.blocks.push(heading(1, "Second chapter"));
    doc.blocks.push(para("tail"));
    let bytes = write(&doc, "epub").unwrap();
    // The first entry is `mimetype`, stored.
    let expected = b"mimetypeapplication/epub+zip";
    assert_eq!(&bytes[30..30 + expected.len()], expected);
    let mut zip = zip::ZipArchive::new(Cursor::new(&bytes[..])).unwrap();
    assert_eq!(zip.by_index(0).unwrap().name(), "mimetype");
    assert_eq!(
        zip.by_index(0).unwrap().compression(),
        zip::CompressionMethod::Stored
    );
    let entries = zip_entries(&bytes);
    let opf_path = opf_path(&entries);
    let dir = opf_path.rsplit_once('/').map_or("", |(d, _)| d);
    let opf = entry_text(&entries, &opf_path);
    let xml = roxmltree::Document::parse(&opf).unwrap();
    let mut manifest = 0;
    for n in xml.descendants().filter(|n| n.tag_name().name() == "item") {
        manifest += 1;
        let href = n.attribute("href").unwrap();
        let full = if dir.is_empty() {
            href.to_string()
        } else {
            format!("{dir}/{href}")
        };
        assert!(entries.iter().any(|(name, _)| *name == full), "{full}");
        assert!(n.attribute("media-type").is_some());
    }
    assert!(manifest >= 5, "{opf}");
    // Every spine item is in the manifest.
    let ids: Vec<&str> = xml
        .descendants()
        .filter(|n| n.tag_name().name() == "item")
        .filter_map(|n| n.attribute("id"))
        .collect();
    for r in xml
        .descendants()
        .filter(|n| n.tag_name().name() == "itemref")
    {
        assert!(ids.contains(&r.attribute("idref").unwrap()));
    }
    // The package states its title, language and identifier.
    assert!(opf.contains("<dc:title>Everything</dc:title>"), "{opf}");
    assert!(opf.contains("<dc:language>en-GB</dc:language>"));
    assert!(opf.contains("urn:uuid:"));
    assert!(opf.contains("dcterms:modified"));
    // The navigation document lists the level-1 headings, and the NCX too.
    let nav = entry_text(&entries, &format!("{dir}/nav.xhtml"));
    assert!(nav.contains(r#"epub:type="toc""#), "{nav}");
    assert!(nav.contains("Everything") && nav.contains("Second chapter"));
    let ncx = entry_text(&entries, &format!("{dir}/toc.ncx"));
    assert!(ncx.contains("Second chapter"));
    // Every part is well formed XML.
    for (name, data) in &entries {
        if name.ends_with(".xhtml") || name.ends_with(".opf") || name.ends_with(".ncx") {
            let s = std::str::from_utf8(data).unwrap();
            roxmltree::Document::parse(s).unwrap_or_else(|e| panic!("{name}: {e}\n{s}"));
        }
    }
    // The picture is in media/.
    assert!(entries
        .iter()
        .any(|(n, _)| n == &format!("{dir}/media/image1.png")));
}

#[test]
fn chapters_split_at_level_one_headings() {
    let mut doc = Document::default();
    doc.blocks = vec![
        para("preface"),
        heading(1, "One"),
        para("a"),
        heading(2, "Inside one"),
        heading(1, "Two"),
        para("b"),
        heading(1, "Three"),
    ];
    let entries = zip_entries(&write(&doc, "epub").unwrap());
    let chapters: Vec<&String> = entries
        .iter()
        .map(|e| &e.0)
        .filter(|n| n.contains("/ch") && n.ends_with(".xhtml"))
        .collect();
    assert_eq!(chapters.len(), 4, "{chapters:?}");
    let one = entry_text(&entries, chapters[1]);
    assert!(one.contains("<h1>One</h1>") && one.contains("Inside one"));
    assert!(!one.contains("Two"));
    // A book with no level-1 heading is one chapter.
    let mut flat = Document::default();
    flat.blocks = vec![para("a"), heading(2, "b"), para("c")];
    let entries = zip_entries(&write(&flat, "epub").unwrap());
    assert_eq!(
        entries
            .iter()
            .filter(|(n, _)| n.contains("/ch") && n.ends_with(".xhtml"))
            .count(),
        1
    );
}

fn first_chapter(doc: &Document) -> String {
    let entries = zip_entries(&write(doc, "epub").unwrap());
    let name = entries
        .iter()
        .map(|e| e.0.clone())
        .find(|n| n.contains("/ch") && n.ends_with(".xhtml"))
        .unwrap();
    entry_text(&entries, &name)
}

#[test]
fn the_title_is_not_shown_twice() {
    // A first heading with the same text: no title page, one h1.
    let mut doc = Document::default();
    doc.meta.title = Some("The Book".to_string());
    doc.blocks = vec![heading(1, "The Book"), para("text")];
    let ch = first_chapter(&doc);
    assert_eq!(ch.matches("<h1").count(), 1, "{ch}");
    let entries = zip_entries(&write(&doc, "epub").unwrap());
    assert_eq!(
        entries
            .iter()
            .filter(|(n, _)| n.contains("/ch") && n.ends_with(".xhtml"))
            .count(),
        1
    );
    // No such heading: the first chapter begins with the title as an h1.
    doc.blocks = vec![para("text"), heading(2, "Sub")];
    let ch = first_chapter(&doc);
    let h1 = ch.find("<h1").expect(&ch);
    assert!(ch[h1..].starts_with("<h1>The Book</h1>"), "{ch}");
    assert!(h1 < ch.find("<p>text").unwrap());
    // With no title at all, nothing is added, and the package still has one.
    doc.meta.title = None;
    doc.blocks = vec![heading(1, "From the heading"), para("x")];
    let ch = first_chapter(&doc);
    assert_eq!(ch.matches("<h1").count(), 1);
    let entries = zip_entries(&write(&doc, "epub").unwrap());
    let opf = entry_text(&entries, &opf_path(&entries));
    assert!(
        opf.contains("<dc:title>From the heading</dc:title>"),
        "{opf}"
    );
}

#[test]
fn notes_are_endnotes_with_links_back() {
    let mut doc = Document::default();
    doc.blocks = vec![
        Block::Paragraph {
            content: vec![text("a"), Inline::Note(vec![para("N1")])],
            align: Align::Left,
        },
        heading(1, "Next"),
        Block::Paragraph {
            content: vec![text("b"), Inline::Note(vec![para("N2")])],
            align: Align::Left,
        },
    ];
    let entries = zip_entries(&write(&doc, "epub").unwrap());
    let names: Vec<&String> = entries.iter().map(|e| &e.0).collect();
    let notes = entry_text(
        &entries,
        names.iter().find(|n| n.ends_with("/notes.xhtml")).unwrap(),
    );
    assert!(notes.contains(r#"epub:type="footnote""#), "{notes}");
    assert!(notes.contains("N1") && notes.contains("N2"));
    assert!(notes.contains(r#"epub:type="backlink""#));
    assert!(
        notes.contains("ch1.xhtml#fnref1") && notes.contains("ch2.xhtml#fnref2"),
        "{notes}"
    );
    let ch1 = entry_text(
        &entries,
        names.iter().find(|n| n.ends_with("/ch1.xhtml")).unwrap(),
    );
    assert!(ch1.contains(r#"epub:type="noteref""#));
    assert!(ch1.contains("notes.xhtml#fn1"), "{ch1}");
    // A book with no notes has no notes file.
    let mut plain_doc = Document::default();
    plain_doc.blocks = vec![para("none")];
    let entries = zip_entries(&write(&plain_doc, "epub").unwrap());
    assert!(!entries.iter().any(|(n, _)| n.ends_with("notes.xhtml")));
}

#[test]
fn svg_pictures_are_kept_as_svg() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>"#;
    let mut doc = Document::default();
    let id = doc.media.add("image/svg+xml", svg.to_vec(), "image1.svg");
    doc.blocks = vec![Block::Paragraph {
        content: vec![Inline::Image {
            media: id,
            alt: "box".to_string(),
            width_pt: None,
            height_pt: None,
        }],
        align: Align::Left,
    }];
    let bytes = write(&doc, "epub").unwrap();
    let entries = zip_entries(&bytes);
    let (_, stored) = entries
        .iter()
        .find(|(n, _)| n.ends_with("media/image1.svg"))
        .unwrap();
    assert_eq!(stored.as_slice(), &svg[..]);
    let opf = entry_text(&entries, &opf_path(&entries));
    assert!(opf.contains(r#"media-type="image/svg+xml""#), "{opf}");
    let back = read_ext(&bytes, "epub");
    assert_eq!(back.media.items()[0].mime, "image/svg+xml");
}

#[test]
fn the_identifier_comes_from_the_content() {
    let uuid = |doc: &Document| {
        let entries = zip_entries(&write(doc, "epub").unwrap());
        let opf = entry_text(&entries, &opf_path(&entries));
        let at = opf.find("urn:uuid:").unwrap();
        opf[at..at + 45].to_string()
    };
    let mut a = Document::default();
    a.blocks = vec![para("one")];
    let mut b = a.clone();
    assert_eq!(uuid(&a), uuid(&b));
    b.blocks = vec![para("two")];
    assert_ne!(uuid(&a), uuid(&b));
    // It is a version 4 style uuid in shape.
    let u = uuid(&a);
    let parts: Vec<usize> = u["urn:uuid:".len()..].split('-').map(str::len).collect();
    assert_eq!(parts, [8, 4, 4, 4, 12]);
}

#[test]
fn text_that_xml_cannot_hold_is_dropped_from_the_pages() {
    let mut doc = Document::default();
    doc.meta.title = Some("T\u{1}itle".to_string());
    doc.blocks = vec![para("a\u{1}b & <c>")];
    let entries = zip_entries(&write(&doc, "epub").unwrap());
    for (name, data) in &entries {
        if name.ends_with(".xhtml") || name.ends_with(".opf") || name.ends_with(".ncx") {
            roxmltree::Document::parse(std::str::from_utf8(data).unwrap())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
    let back = read_ext(&write(&doc, "epub").unwrap(), "epub");
    assert_eq!(blocks_text(&back.blocks), "Title|ab & <c>|");
}

#[test]
fn an_empty_document_writes_a_book_that_reads_back_empty() {
    let doc = Document::default();
    let bytes = write(&doc, "epub").unwrap();
    let entries = zip_entries(&bytes);
    let opf = entry_text(&entries, &opf_path(&entries));
    assert!(opf.contains("<dc:title>Untitled</dc:title>"), "{opf}");
    assert!(opf.contains("<dc:language>en</dc:language>"), "{opf}");
    let back = read_ext(&bytes, "epub");
    assert!(back.blocks.is_empty());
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
fn written_epub_opens_in_pandoc() {
    let Some(pandoc) = pandoc() else {
        eprintln!("skipped: pandoc was not found");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("everything.epub");
    std::fs::write(&file, write(&everything(), "epub").unwrap()).unwrap();
    let mut cmd = std::process::Command::new(pandoc);
    cmd.args(["-f", "epub", "-t", "plain"]).arg(&file);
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
}
