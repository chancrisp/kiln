//! Tests of the EPUB reader and writer and of the MOBI reader.

#![allow(clippy::field_reassign_with_default)]

mod common;
#[path = "ebooks/mobi.rs"]
mod mobi;
#[path = "ebooks/writing.rs"]
mod writing;

use std::path::PathBuf;

use common::{everything, para, text, tiny_png};
use kiln_doc::model::{Align, Block, Document, Inline};
use kiln_doc::read::read;
use kiln_doc::zipped::Writer;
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

fn read_ext(bytes: &[u8], ext: &str) -> Document {
    read(bytes, ext, None, &no_cancel).unwrap()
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

fn blocks_text(blocks: &[Block]) -> String {
    let mut out = String::new();
    for b in blocks {
        match b {
            Block::Heading { content, .. } | Block::Paragraph { content, .. } => {
                out.push_str(&plain(content));
                out.push('|');
            }
            Block::List { items, .. } => items.iter().for_each(|i| out.push_str(&blocks_text(i))),
            Block::Quote(inner) => out.push_str(&blocks_text(inner)),
            Block::Table(t) => t
                .rows
                .iter()
                .flatten()
                .for_each(|c| out.push_str(&blocks_text(&c.blocks))),
            Block::Code { text, .. } => {
                out.push_str(text);
                out.push('|');
            }
            Block::PageBreak => out.push_str("<PB>|"),
            Block::Rule => {}
            Block::Styled { block, .. } => {
                out.push_str(&blocks_text(std::slice::from_ref(&**block)))
            }
        }
    }
    out
}

/// Checks what `sample.epub` and `sample.mobi` have in common.
fn assert_fixture_structure(doc: &Document) {
    assert_eq!(doc.meta.title.as_deref(), Some("Kiln fixture"));
    let has_glaze = doc.blocks.iter().any(|b| match b {
        Block::List { items, .. } => items.iter().any(|i| blocks_text(i).contains("glaze")),
        _ => false,
    });
    assert!(has_glaze, "{:?}", doc.blocks);
}

#[test]
fn fixture_epub_structure() {
    let doc = read_ext(&fixture("sample.epub"), "epub");
    assert_fixture_structure(&doc);
    assert_eq!(doc.meta.language.as_deref(), Some("en-US"));
    // The title page and the chapter are two chapters, with a break between.
    assert!(doc.blocks.iter().any(|b| matches!(b, Block::PageBreak)));
    assert!(doc.blocks.iter().any(|b| matches!(b, Block::Table(_))));
}

#[test]
fn fixture_mobi_structure() {
    let doc = read_ext(&fixture("sample.mobi"), "mobi");
    assert_fixture_structure(&doc);
}

#[test]
fn fixture_azw3_is_kf8_only_and_unsupported() {
    // sample.azw3 has a version 8 header and no MOBI 6 part before it.
    assert!(matches!(
        read(&fixture("sample.azw3"), "azw3", None, &no_cancel),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        read(&fixture("sample.azw3"), "mobi", None, &no_cancel),
        Err(Error::Unsupported(_))
    ));
}

// ---- EPUB: reading ----

const OPF_NS: &str =
    r#"xmlns="http://www.idpf.org/2007/opf" xmlns:dc="http://purl.org/dc/elements/1.1/""#;

fn xhtml(body: &str) -> Vec<u8> {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\"><head><title>x</title></head><body>{body}</body></html>"
    )
    .into_bytes()
}

/// Builds an EPUB whose package file is `{dir}content.opf`.
fn epub(dir: &str, manifest: &str, spine: &str, files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut zip = Writer::new();
    zip.stored("mimetype", b"application/epub+zip");
    zip.deflated(
        "META-INF/container.xml",
        format!(
            r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="{dir}content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#
        )
        .as_bytes(),
    );
    let opf = format!(
        r#"<?xml version="1.0"?><package version="3.0" {OPF_NS}><metadata><dc:title>Built</dc:title><dc:language>en</dc:language></metadata><manifest>{manifest}</manifest><spine>{spine}</spine></package>"#
    );
    zip.deflated(&format!("{dir}content.opf"), opf.as_bytes());
    for (name, bytes) in files {
        zip.deflated(name, bytes);
    }
    zip.finish()
}

fn item(id: &str, href: &str) -> String {
    format!(r#"<item id="{id}" href="{href}" media-type="application/xhtml+xml"/>"#)
}

fn ref_(id: &str) -> String {
    format!(r#"<itemref idref="{id}"/>"#)
}

#[test]
fn chapters_are_read_in_spine_order_with_page_breaks_between() {
    let bytes = epub(
        "OEBPS/",
        &(item("a", "a.xhtml") + &item("b", "b.xhtml") + &item("c", "c.xhtml")),
        &(ref_("c") + &ref_("a") + &ref_("b")),
        &[
            ("OEBPS/a.xhtml", xhtml("<p>alpha</p>")),
            ("OEBPS/b.xhtml", xhtml("<p>beta</p>")),
            ("OEBPS/c.xhtml", xhtml("<p>gamma</p>")),
        ],
    );
    let doc = read_ext(&bytes, "epub");
    assert_eq!(
        blocks_text(&doc.blocks),
        "gamma|<PB>|alpha|<PB>|beta|".to_string()
    );
    assert_eq!(doc.meta.title.as_deref(), Some("Built"));
}

#[test]
fn pictures_resolve_relative_to_the_chapter_and_stay_inside_the_package() {
    let body = r#"<p><img src="../img/a.png" alt="inside"/><img src="../../../evil.png" alt="outside"/><img src="http://x.example/r.png" alt="remote"/></p>"#;
    let bytes = epub(
        "OEBPS/",
        &item("a", "text/a.xhtml"),
        &ref_("a"),
        &[
            ("OEBPS/text/a.xhtml", xhtml(body)),
            ("OEBPS/img/a.png", tiny_png()),
            ("evil.png", tiny_png()),
        ],
    );
    let doc = read_ext(&bytes, "epub");
    assert_eq!(doc.media.items().len(), 1);
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks)
    };
    assert!(matches!(content[0], Inline::Image { .. }));
    // The pictures that are refused leave their alternative text.
    assert_eq!(plain(&content[1..]), "outsideremote");
}

#[test]
fn drm_epub_is_protected() {
    let mut zip = Writer::new();
    zip.stored("mimetype", b"application/epub+zip");
    zip.deflated(
        "META-INF/container.xml",
        br#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="c.opf"/></rootfiles></container>"#,
    );
    zip.deflated(
        "META-INF/encryption.xml",
        br#"<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#"><enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.w3.org/2001/04/xmlenc#aes128-cbc"/><enc:CipherData><enc:CipherReference URI="a.xhtml"/></enc:CipherData></enc:EncryptedData></encryption>"#,
    );
    assert!(matches!(
        read(&zip.finish(), "epub", None, &no_cancel),
        Err(Error::Protected)
    ));
}

#[test]
fn font_obfuscation_is_not_drm() {
    let mut files = vec![("OEBPS/a.xhtml", xhtml("<p>fine</p>"))];
    files.push((
        "META-INF/encryption.xml",
        br#"<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#"><enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.idpf.org/2008/embedding"/><enc:CipherData><enc:CipherReference URI="OEBPS/f.otf"/></enc:CipherData></enc:EncryptedData></encryption>"#.to_vec(),
    ));
    let bytes = epub("OEBPS/", &item("a", "a.xhtml"), &ref_("a"), &files);
    let doc = read_ext(&bytes, "epub");
    assert_eq!(blocks_text(&doc.blocks), "fine|");
}

#[test]
fn spine_outside_package_is_damaged() {
    for href in [
        "../../outside.xhtml",
        "a/../../../b.xhtml",
        "/abs.xhtml",
        "C:/x.xhtml",
    ] {
        let bytes = epub(
            "OEBPS/",
            &item("a", href),
            &ref_("a"),
            &[
                ("outside.xhtml", xhtml("<p>no</p>")),
                ("x.xhtml", xhtml("<p>no</p>")),
            ],
        );
        let result = read(&bytes, "epub", None, &no_cancel);
        assert!(
            matches!(result, Err(Error::Damaged(_))),
            "{href}: {result:?}"
        );
    }
}

#[test]
fn an_epub_without_a_spine_or_container_is_damaged() {
    let bytes = epub("OEBPS/", &item("a", "a.xhtml"), "", &[]);
    assert!(matches!(
        read(&bytes, "epub", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    let mut zip = Writer::new();
    zip.stored("mimetype", b"application/epub+zip");
    assert!(matches!(
        read(&zip.finish(), "epub", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    assert!(matches!(
        read(b"not a zip", "epub", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
}

#[test]
fn a_doctype_in_the_package_file_is_damaged() {
    let mut zip = Writer::new();
    zip.stored("mimetype", b"application/epub+zip");
    zip.deflated(
        "META-INF/container.xml",
        br#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="c.opf"/></rootfiles></container>"#,
    );
    zip.deflated(
        "c.opf",
        b"<?xml version=\"1.0\"?><!DOCTYPE package [<!ENTITY a \"b\">]><package/>",
    );
    assert!(matches!(
        read(&zip.finish(), "epub", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
}

#[test]
fn notes_in_another_file_become_notes_and_the_notes_file_is_not_a_chapter() {
    let a = r#"<p>First<a epub:type="noteref" href="notes.xhtml#n1">1</a> and second<a epub:type="noteref" href="notes.xhtml#n2">2</a>.</p>"#;
    let notes = r#"<aside epub:type="footnote" id="n1"><p>Note one.</p></aside><aside epub:type="footnote" id="n2"><p>Note two.</p></aside>"#;
    let bytes = epub(
        "OEBPS/",
        &(item("a", "a.xhtml") + &item("n", "notes.xhtml")),
        &(ref_("a") + &ref_("n")),
        &[
            ("OEBPS/a.xhtml", xhtml(a)),
            ("OEBPS/notes.xhtml", xhtml(notes)),
        ],
    );
    let doc = read_ext(&bytes, "epub");
    assert_eq!(doc.blocks.len(), 1, "{:?}", doc.blocks);
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!()
    };
    let notes: Vec<&Vec<Block>> = content
        .iter()
        .filter_map(|i| match i {
            Inline::Note(n) => Some(n),
            _ => None,
        })
        .collect();
    assert_eq!(notes.len(), 2);
    assert_eq!(blocks_text(notes[0]), "Note one.|");
    assert_eq!(blocks_text(notes[1]), "Note two.|");
}

/// The number of notes anywhere in `blocks`.
fn count_notes(blocks: &[Block]) -> usize {
    blocks
        .iter()
        .map(|b| match b {
            Block::Paragraph { content, .. } => content
                .iter()
                .filter(|i| matches!(i, Inline::Note(_)))
                .count(),
            _ => 0,
        })
        .sum()
}

#[test]
fn a_note_that_many_links_name_is_taken_once_for_the_whole_book() {
    let link = |href: &str| format!(r#"<p>x<a epub:type="noteref" href="{href}">1</a></p>"#);
    let a = link("notes.xhtml#n1") + &link("./notes.xhtml#n1") + &link("x/../notes.xhtml#n1");
    let b = link("notes.xhtml#n1");
    let notes = r#"<aside epub:type="footnote" id="n1"><p>Note one.</p></aside>"#;
    let bytes = epub(
        "OEBPS/",
        &(item("a", "a.xhtml") + &item("b", "b.xhtml") + &item("n", "notes.xhtml")),
        &(ref_("a") + &ref_("b") + &ref_("n")),
        &[
            ("OEBPS/a.xhtml", xhtml(&a)),
            ("OEBPS/b.xhtml", xhtml(&b)),
            ("OEBPS/notes.xhtml", xhtml(notes)),
        ],
    );
    let doc = read_ext(&bytes, "epub");
    assert_eq!(count_notes(&doc.blocks), 1, "{:?}", doc.blocks);
}

#[test]
fn a_note_inside_a_note_is_not_a_note_of_its_own() {
    let a = r#"<p>x<a epub:type="noteref" href="notes.xhtml#n1">1</a></p>"#;
    let notes = r#"<aside epub:type="footnote" id="n1"><p>Outer.</p><aside epub:type="footnote" id="n2"><p>Inner.</p></aside></aside>"#;
    let bytes = epub(
        "OEBPS/",
        &(item("a", "a.xhtml") + &item("n", "notes.xhtml")),
        &(ref_("a") + &ref_("n")),
        &[
            ("OEBPS/a.xhtml", xhtml(a)),
            ("OEBPS/notes.xhtml", xhtml(notes)),
        ],
    );
    let doc = read_ext(&bytes, "epub");
    assert_eq!(doc.blocks.len(), 1, "{:?}", doc.blocks);
}

#[test]
fn a_chapter_that_a_note_was_taken_from_keeps_its_other_text() {
    let a = r#"<p>First<a epub:type="noteref" href="b.xhtml#n1">1</a>.</p>"#;
    let b = r#"<p>Chapter text.</p><aside epub:type="footnote" id="n1"><p>Note one.</p></aside>"#;
    let bytes = epub(
        "OEBPS/",
        &(item("a", "a.xhtml") + &item("b", "b.xhtml")),
        &(ref_("a") + &ref_("b")),
        &[("OEBPS/a.xhtml", xhtml(a)), ("OEBPS/b.xhtml", xhtml(b))],
    );
    let doc = read_ext(&bytes, "epub");
    let text = blocks_text(&doc.blocks);
    assert!(text.contains("Chapter text."), "{text}");
    assert!(!text.contains("Note one."), "{text}");
    assert_eq!(count_notes(&doc.blocks), 1, "{:?}", doc.blocks);
}

#[test]
fn a_repeated_note_reference_shows_the_links_text_and_a_loose_note_stays() {
    let a = r#"<p>One<a epub:type="noteref" href="notes.xhtml#n1">7</a> again<a epub:type="noteref" href="notes.xhtml#n1">7</a>.</p>"#;
    let notes = r#"<aside epub:type="footnote" id="n1"><p>Note one.</p></aside><aside epub:type="footnote" id="n9"><p>Loose note.</p></aside>"#;
    let bytes = epub(
        "OEBPS/",
        &(item("a", "a.xhtml") + &item("n", "notes.xhtml")),
        &(ref_("a") + &ref_("n")),
        &[
            ("OEBPS/a.xhtml", xhtml(a)),
            ("OEBPS/notes.xhtml", xhtml(notes)),
        ],
    );
    let doc = read_ext(&bytes, "epub");
    let text = blocks_text(&doc.blocks);
    assert_eq!(count_notes(&doc.blocks), 1, "{text}");
    assert!(text.contains("again[7]"), "{text}");
    assert!(!text.contains("notes.xhtml"), "{text}");
    // No link names the second note, so it stays where it was.
    assert!(text.contains("Loose note."), "{text}");
}

#[test]
fn a_chapter_keeps_its_own_notes_when_an_earlier_chapter_took_one_of_them() {
    let a = r#"<p>First<a epub:type="noteref" href="b.xhtml#n1">1</a>.</p>"#;
    let b = r##"<p>Mine<a epub:type="noteref" href="#n1">1</a>.</p><section class="footnotes"><ol><li id="n1"><p>Note one.</p></li></ol></section>"##;
    let bytes = epub(
        "OEBPS/",
        &(item("a", "a.xhtml") + &item("b", "b.xhtml")),
        &(ref_("a") + &ref_("b")),
        &[("OEBPS/a.xhtml", xhtml(a)), ("OEBPS/b.xhtml", xhtml(b))],
    );
    let doc = read_ext(&bytes, "epub");
    assert_eq!(count_notes(&doc.blocks), 2, "{:?}", doc.blocks);
    for block in &doc.blocks {
        if let Block::Paragraph { content, .. } = block {
            for i in content {
                if let Inline::Note(n) = i {
                    assert_eq!(blocks_text(n), "Note one.|");
                }
            }
        }
    }
}

#[test]
fn links_to_another_chapter_become_anchors() {
    let a = r#"<p><a href="b.xhtml#target">see b</a> and <a href="c.xhtml">no fragment</a></p>"#;
    let b = r#"<h2 id="target">Target</h2>"#;
    let bytes = epub(
        "OEBPS/",
        &(item("a", "a.xhtml") + &item("b", "b.xhtml") + &item("c", "c.xhtml")),
        &(ref_("a") + &ref_("b") + &ref_("c")),
        &[
            ("OEBPS/a.xhtml", xhtml(a)),
            ("OEBPS/b.xhtml", xhtml(b)),
            ("OEBPS/c.xhtml", xhtml("<p>c</p>")),
        ],
    );
    let doc = read_ext(&bytes, "epub");
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!()
    };
    assert!(matches!(&content[0], Inline::Link { href, .. } if href == "#target"));
    assert!(matches!(&doc.blocks[2], Block::Heading { id: Some(id), .. } if id == "target"));
}
