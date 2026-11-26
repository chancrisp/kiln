//! A hostile file that Word and LibreOffice would lead if installed, read by
//! Kiln's own engine. `KILN_TEST_NO_HELPERS` is process-wide, so this is the
//! only test in its file.

#[path = "../../../tests/support/mod.rs"]
mod support;

use std::time::Duration;

use lopdf::Document;
use support::{convert_doc, files_in, fixture, kiln_does, stage};

/// Removes the variable when dropped, even if the test panics.
struct HelpersHidden;

impl HelpersHidden {
    fn new() -> Self {
        std::env::set_var("KILN_TEST_NO_HELPERS", "1");
        HelpersHidden
    }
}

impl Drop for HelpersHidden {
    fn drop(&mut self) {
        std::env::remove_var("KILN_TEST_NO_HELPERS");
    }
}

#[test]
fn remote_picture_docx_to_pdf_fetches_nothing() {
    kiln_does("docx", "pdf");
    let (dir, docx) = stage(&fixture("hostile/remote-picture.docx"));

    // The picture really is a reference to somewhere else, so a PDF with no
    // picture in it shows nothing was fetched.
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&docx).unwrap()).unwrap();
    let mut rels = String::new();
    std::io::Read::read_to_string(
        &mut zip.by_name("word/_rels/document.xml.rels").unwrap(),
        &mut rels,
    )
    .unwrap();
    assert!(
        rels.contains(r#"TargetMode="External""#) && rels.contains("http://"),
        "{rels}"
    );

    let (result, took) = {
        let _hidden = HelpersHidden::new();
        convert_doc(&docx, "pdf")
    };
    let out = result.expect("a DOCX with a remote picture converts");
    assert!(took < Duration::from_secs(30), "took {took:?}");
    assert_eq!(
        files_in(dir.path()),
        ["remote-picture.docx", "remote-picture.pdf"]
    );

    let doc = Document::load(&out).expect("the PDF parses");
    assert!(!doc.get_pages().is_empty());
    let images = doc
        .objects
        .values()
        .filter(|o| {
            o.as_stream()
                .ok()
                .and_then(|s| s.dict.get(b"Subtype").ok())
                .and_then(|s| s.as_name().ok())
                == Some(b"Image".as_slice())
        })
        .count();
    assert_eq!(images, 0, "the PDF holds a picture that was never local");
}
