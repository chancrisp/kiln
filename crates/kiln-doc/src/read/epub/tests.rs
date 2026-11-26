//! Tests of the caps, which apply to the whole book, and of the cancel poll.
//! They need the crate-private entry point with small caps.

use std::cell::Cell;

use super::*;
use crate::zipped::Writer;

/// A book of `chapters` chapters, each holding `paragraphs` paragraphs.
fn book(chapters: usize, paragraphs: usize, extra: &str) -> Vec<u8> {
    let mut zip = Writer::new();
    zip.stored("mimetype", b"application/epub+zip");
    zip.deflated(
        "META-INF/container.xml",
        br#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="c.opf"/></rootfiles></container>"#,
    );
    let mut manifest = String::new();
    let mut spine = String::new();
    for i in 0..chapters {
        manifest.push_str(&format!(
            r#"<item id="c{i}" href="c{i}.xhtml" media-type="application/xhtml+xml"/>"#
        ));
        spine.push_str(&format!(r#"<itemref idref="c{i}"/>"#));
        let body = format!("{}{extra}", "<p>x</p>".repeat(paragraphs));
        zip.deflated(
            &format!("c{i}.xhtml"),
            format!("<html><body>{body}</body></html>").as_bytes(),
        );
    }
    let opf = format!(
        r#"<package xmlns="http://www.idpf.org/2007/opf"><manifest>{manifest}</manifest><spine>{spine}</spine></package>"#
    );
    zip.deflated("c.opf", opf.as_bytes());
    zip.finish()
}

fn caps(blocks: usize, cells: usize, media: u64) -> Caps {
    Caps {
        blocks,
        cells,
        media,
    }
}

fn read(bytes: &[u8], caps: Caps) -> Result<Document> {
    read_epub_with(bytes, &|| false, caps)
}

#[test]
fn the_block_cap_counts_the_whole_book_not_each_chapter() {
    // Three chapters of four paragraphs, and two page breaks between them.
    let bytes = book(3, 4, "");
    assert!(read(&bytes, caps(14, 100, 1 << 20)).is_ok());
    assert!(matches!(
        read(&bytes, caps(13, 100, 1 << 20)),
        Err(Error::TooLarge(_))
    ));
    // Each chapter alone is far under the cap.
    assert!(read(&book(1, 4, ""), caps(13, 100, 1 << 20)).is_ok());
}

#[test]
fn the_cell_cap_counts_the_whole_book() {
    let table = "<table><tr><td>a</td><td>b</td></tr></table>";
    let bytes = book(3, 0, table);
    assert!(read(&bytes, caps(100, 6, 1 << 20)).is_ok());
    assert!(matches!(
        read(&bytes, caps(100, 5, 1 << 20)),
        Err(Error::TooLarge(_))
    ));
}

#[test]
fn the_media_cap_counts_the_whole_book() {
    let png = {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    };
    // Two chapters, each with its own picture.
    let mut zip = Writer::new();
    zip.deflated(
        "META-INF/container.xml",
        br#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="c.opf"/></rootfiles></container>"#,
    );
    zip.deflated(
        "c.opf",
        br#"<package xmlns="http://www.idpf.org/2007/opf"><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/><item id="b" href="b.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="a"/><itemref idref="b"/></spine></package>"#,
    );
    let mut other = png.clone();
    other.extend_from_slice(b"trailing bytes that make this picture differ");
    zip.deflated("a.xhtml", b"<html><body><img src=\"a.png\"/></body></html>");
    zip.deflated("b.xhtml", b"<html><body><img src=\"b.png\"/></body></html>");
    zip.deflated("a.png", &png);
    zip.deflated("b.png", &other);
    let bytes = zip.finish();
    let both = (png.len() + other.len()) as u64;
    let doc = read(&bytes, caps(100, 100, both)).unwrap();
    assert_eq!(doc.media.items().len(), 2);
    assert!(matches!(
        read(&bytes, caps(100, 100, both - 1)),
        Err(Error::TooLarge(_))
    ));
}

#[test]
fn page_breaks_between_chapters_count_as_blocks() {
    let bytes = book(2, 1, "");
    assert!(read(&bytes, caps(3, 100, 1 << 20)).is_ok());
    assert!(matches!(
        read(&bytes, caps(2, 100, 1 << 20)),
        Err(Error::TooLarge(_))
    ));
}

#[test]
fn cancel_is_polled_before_each_chapter_and_while_one_is_read() {
    let bytes = book(5, 1, "");
    let big = caps(10_000, 10_000, 1 << 20);
    // A poll that answers yes only from its Nth call on.
    let run = |bytes: &[u8], n: usize| {
        let calls = Cell::new(0usize);
        let cancel = || {
            calls.set(calls.get() + 1);
            calls.get() >= n
        };
        (read_epub_with(bytes, &cancel, big), calls.get())
    };
    // The first poll comes before anything is read, then one before each
    // chapter.
    for n in 1..=6 {
        let (result, calls) = run(&bytes, n);
        assert!(matches!(result, Err(Error::Cancelled)), "{n}");
        assert_eq!(calls, n);
    }
    // A poll that never says yes reads it all.
    let (result, calls) = run(&bytes, usize::MAX);
    assert_eq!(result.unwrap().blocks.len(), 5 + 4);
    assert_eq!(calls, 1 + 5);
    // One long chapter is polled inside the HTML reader as well.
    let long = book(1, 5000, "");
    let (result, calls) = run(&long, 3);
    assert!(matches!(result, Err(Error::Cancelled)));
    assert_eq!(calls, 3);
    let (result, calls) = run(&long, usize::MAX);
    assert_eq!(result.unwrap().blocks.len(), 5000);
    assert!(calls > 3, "{calls}");
}
