//! Tests of the document model and the guarded primitives.

use std::io::{Cursor, Write};

use kiln_doc::limits::{MAX_ARCHIVE_BYTES, MAX_DEPTH, MAX_ENTRIES, MAX_ENTRY_BYTES};
use kiln_doc::model::{Align, Block, Document, Inline, Style};
use kiln_doc::normalise::normalise;
use kiln_doc::text::{decode, decode_with_codepage};
use kiln_doc::zipped::{Archive, Writer};
use kiln_doc::{xml, Error};

fn raw_zip(entries: &[(&str, &[u8])], deflate: bool) -> Vec<u8> {
    let method = if deflate {
        zip::CompressionMethod::Deflated
    } else {
        zip::CompressionMethod::Stored
    };
    let options = zip::write::SimpleFileOptions::default().compression_method(method);
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        w.start_file(*name, options).unwrap();
        w.write_all(bytes).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// Overwrites `bytes[at..at + new.len()]` after every occurrence of `sig`
/// (an offset is counted from the start of the signature).
fn patch(bytes: &mut [u8], sig: &[u8], offset: usize, new: &[u8]) {
    let mut i = 0;
    while i + sig.len() <= bytes.len() {
        if &bytes[i..i + sig.len()] == sig {
            bytes[i + offset..i + offset + new.len()].copy_from_slice(new);
            i += sig.len();
        } else {
            i += 1;
        }
    }
}

#[test]
fn zip_entry_lying_about_size_stops_at_cap() {
    let big = vec![b'a'; MAX_ENTRY_BYTES as usize + 1];
    let mut zipped = raw_zip(&[("big.xml", &big)], true);
    drop(big);
    let ten = 10u32.to_le_bytes();
    patch(&mut zipped, &[0x50, 0x4B, 0x03, 0x04], 22, &ten);
    patch(&mut zipped, &[0x50, 0x4B, 0x01, 0x02], 24, &ten);
    let mut archive = Archive::open(&zipped).unwrap();
    assert!(matches!(archive.read("big.xml"), Err(Error::TooLarge(_))));
}

#[test]
fn zip_total_stops_at_archive_cap() {
    let chunk = vec![0u8; (MAX_ENTRY_BYTES - 1024 * 1024) as usize];
    let names = ["a", "b", "c", "d", "e"];
    let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (*n, chunk.as_slice())).collect();
    assert!(chunk.len() as u64 * 4 < MAX_ARCHIVE_BYTES);
    assert!(chunk.len() as u64 * 5 > MAX_ARCHIVE_BYTES);
    let zipped = raw_zip(&entries, true);
    drop(entries);
    drop(chunk);
    let mut archive = Archive::open(&zipped).unwrap();
    for name in &names[..4] {
        assert!(archive.read(name).unwrap().is_some());
    }
    assert!(matches!(archive.read("e"), Err(Error::TooLarge(_))));
}

#[test]
fn zip_with_10001_entries_is_too_large() {
    let names: Vec<String> = (0..=MAX_ENTRIES).map(|i| format!("f{i}")).collect();
    let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"x"[..])).collect();
    let zipped = raw_zip(&entries, false);
    assert!(matches!(Archive::open(&zipped), Err(Error::TooLarge(_))));
    let ok = raw_zip(&entries[..MAX_ENTRIES], false);
    assert_eq!(Archive::open(&ok).unwrap().names().len(), MAX_ENTRIES);
}

#[test]
fn zip_encrypted_entry_is_protected() {
    let mut zipped = raw_zip(&[("secret.xml", b"hello world")], false);
    patch(&mut zipped, &[0x50, 0x4B, 0x03, 0x04], 6, &[1]);
    patch(&mut zipped, &[0x50, 0x4B, 0x01, 0x02], 8, &[1]);
    let mut archive = Archive::open(&zipped).unwrap();
    assert!(matches!(archive.read("secret.xml"), Err(Error::Protected)));
}

#[test]
fn zip_name_with_dotdot_is_never_found() {
    let zipped = raw_zip(&[("../x", b"1"), ("ok", b"2"), ("/abs", b"3")], false);
    let mut archive = Archive::open(&zipped).unwrap();
    assert!(archive.read("../x").unwrap().is_none());
    assert!(archive.read("/abs").unwrap().is_none());
    assert!(archive.read("C:/x").unwrap().is_none());
    assert_eq!(archive.read("ok").unwrap().as_deref(), Some(&b"2"[..]));
    assert!(archive.read("missing").unwrap().is_none());
}

#[test]
fn xml_with_doctype_is_damaged() {
    let laughs = r#"<?xml version="1.0"?>
<!DOCTYPE lolz [
 <!ENTITY lol "lol">
 <!ENTITY lol2 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;">
 <!ENTITY lol3 "&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;">
]>
<lolz>&lol3;</lolz>"#;
    assert!(matches!(xml::parse(laughs), Err(Error::Damaged(_))));
    assert!(xml::parse("<a b='1'>text</a>").is_ok());
}

#[test]
fn xml_escaping() {
    assert_eq!(xml::escape("a & <b>"), "a &amp; &lt;b&gt;");
    assert_eq!(xml::escape_attr("say \"hi\"\n"), "say &quot;hi&quot;&#10;");
    assert!(matches!(
        xml::escape("plain"),
        std::borrow::Cow::Borrowed(_)
    ));
}

#[test]
fn decode_handles_bom_utf8_utf16le_and_1252() {
    assert_eq!(decode(b"\xFF\xFEh\0i\0"), "hi");
    assert_eq!(decode(b"\xFE\xFF\0h\0i"), "hi");
    assert_eq!(decode(b"\xEF\xBB\xBFhi"), "hi");
    assert_eq!(decode("café".as_bytes()), "café");
    assert_eq!(decode_with_codepage(b"caf\xE9", 1252), "café");
    assert_eq!(decode_with_codepage(b"\x80", 1252), "\u{20AC}");
}

fn text(s: &str, style: Style) -> Inline {
    Inline::Text {
        text: s.to_string(),
        style,
    }
}

fn para(content: Vec<Inline>) -> Block {
    Block::Paragraph {
        content,
        align: Align::default(),
    }
}

#[test]
fn normalise_merges_runs_and_flattens_past_depth() {
    let mut block = para(vec![text("deep", Style::empty())]);
    for _ in 0..MAX_DEPTH + 10 {
        block = Block::Quote(vec![block]);
    }
    let mut doc = Document {
        blocks: vec![
            para(vec![]),
            para(vec![
                text("a", Style::BOLD),
                text("b", Style::BOLD),
                text("c", Style::ITALIC),
            ]),
            Block::Heading {
                level: 9,
                content: vec![text("h", Style::empty())],
                id: None,
            },
            block,
            para(vec![text("", Style::empty())]),
        ],
        ..Document::default()
    };
    normalise(&mut doc);

    assert_eq!(doc.blocks.len(), 3);
    match &doc.blocks[0] {
        Block::Paragraph { content, .. } => assert_eq!(
            content,
            &vec![text("ab", Style::BOLD), text("c", Style::ITALIC)]
        ),
        other => panic!("{other:?}"),
    }
    assert!(matches!(&doc.blocks[1], Block::Heading { level: 6, .. }));

    let mut levels = 0;
    let mut cur = &doc.blocks[2];
    while let Block::Quote(inner) = cur {
        levels += 1;
        cur = &inner[0];
    }
    assert_eq!(levels, MAX_DEPTH);
    match cur {
        Block::Paragraph { content, .. } => {
            assert_eq!(content, &vec![text("deep", Style::empty())])
        }
        other => panic!("{other:?}"),
    }
    // Dropping a tree this deep must not matter here: normalise made it shallow.
}

#[test]
fn normalise_fills_ragged_rows() {
    use kiln_doc::model::{Cell, Table};
    let cell = |s: &str| Cell {
        blocks: vec![para(vec![text(s, Style::empty())])],
        ..Cell::default()
    };
    let mut doc = Document {
        blocks: vec![Block::Table(Table {
            rows: vec![vec![cell("1"), cell("2"), cell("3")], vec![cell("4")]],
            ..Table::default()
        })],
        ..Document::default()
    };
    normalise(&mut doc);
    let Block::Table(t) = &doc.blocks[0] else {
        panic!()
    };
    assert!(t.rows.iter().all(|r| r.len() == 3));
}

#[test]
fn media_dedups_by_content() {
    let mut doc = Document::default();
    let a = doc.media.add("image/png", vec![1, 2, 3], "a.png");
    let b = doc.media.add("image/png", vec![1, 2, 3], "b.png");
    let c = doc.media.add("image/png", vec![4], "c.png");
    assert_eq!(a, b);
    assert_ne!(a, c);
    assert_eq!(doc.media.get(c).unwrap().bytes, vec![4]);
}

#[test]
fn writer_is_deterministic() {
    let build = || {
        let mut w = Writer::new();
        w.stored("mimetype", b"application/epub+zip");
        w.deflated("a/b.xml", b"<a>hello hello hello hello</a>");
        w.finish()
    };
    let (one, two) = (build(), build());
    assert_eq!(one, two);
    let mut archive = Archive::open(&one).unwrap();
    assert_eq!(archive.names(), vec!["mimetype", "a/b.xml"]);
    assert_eq!(
        archive.read("a/b.xml").unwrap().unwrap(),
        b"<a>hello hello hello hello</a>"
    );
    // The fixed date 1980-01-01 is DOS date 0x0021 at offset 12 of the first local header.
    assert_eq!(&one[10..14], &[0, 0, 0x21, 0]);
}

/// Every XML parse goes through `xml::parse`, which refuses a file nested
/// deeper than the parser's stack holds. A direct roxmltree call skips that.
#[test]
fn no_source_file_parses_xml_but_through_the_guard() {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&src, &mut files);
    for file in files {
        if file.file_name().is_some_and(|n| n == "xml.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            !text.contains("roxmltree::Document::parse") && !text.contains("Document::parse("),
            "{} parses XML directly",
            file.display()
        );
    }
}

// The zip pre-check walks the central directory headers that are really
// there, for each end record the zip reader would try. These tests build the
// files by hand.

/// A short end record, with the two counts written independently: `on_disk`
/// at +8, which the zip reader loops over, and `total` at +10.
fn eocd(on_disk: u16, total: u16, size: u32, offset: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&on_disk.to_le_bytes());
    out.extend_from_slice(&total.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn names(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("f{i}")).collect()
}

/// A real zip file of `n` one-byte entries, stored.
fn zip_of(n: usize) -> Vec<u8> {
    let names = names(n);
    let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"x"[..])).collect();
    raw_zip(&entries, false)
}

/// Where the central directory starts in a zip file that the zip writer made.
fn directory_start(zipped: &[u8]) -> usize {
    zipped
        .windows(4)
        .position(|w| w == [0x50, 0x4B, 0x01, 0x02])
        .expect("a central directory")
}

/// `zipped` with its short end record replaced by ZIP64 records for the
/// same directory and then a short end record with the markers `short`.
/// `prefix` bytes are put in front of everything.
fn with_zip64(zipped: &[u8], files: u64, short: (u16, u32, u32), prefix: usize) -> Vec<u8> {
    let dir = directory_start(zipped) as u64;
    let end = zipped.len() - 22;
    let mut out = vec![0u8; prefix];
    out.extend_from_slice(&zipped[..end]);
    let record = (out.len() - prefix) as u64;
    out.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
    out.extend_from_slice(&44u64.to_le_bytes());
    out.extend_from_slice(&45u16.to_le_bytes());
    out.extend_from_slice(&45u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    // Files on this disk is the smaller one, so that reading the wrong
    // field would show.
    out.extend_from_slice(&files.min(1).to_le_bytes());
    out.extend_from_slice(&files.to_le_bytes());
    out.extend_from_slice(&(record - dir).to_le_bytes());
    out.extend_from_slice(&dir.to_le_bytes());
    out.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&record.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    let (count, size, offset) = short;
    out.extend_from_slice(&eocd(count, count, size, offset));
    out
}

fn assert_too_large(bytes: &[u8]) {
    let err = Archive::open(bytes).err().expect("refused");
    assert!(matches!(err, Error::TooLarge(_)), "{err:?}");
}

#[test]
fn a_stray_end_record_in_a_stored_entry_does_not_refuse_the_file() {
    // Compressed or JPEG data can hold the four bytes of an end record by
    // chance. One that declares 60,000 entries must not make a good file be
    // refused, whether its offset points nowhere or at the real directory.
    for at_directory in [false, true] {
        let build = |offset: u32| {
            let stray = eocd(60_000, 60_000, 0, offset);
            let data = [&[7u8; 30][..], &stray, &[7u8; 30]].concat();
            (raw_zip(&[("a.xml", &data), ("b.xml", b"b")], false), data)
        };
        let (probe, _) = build(0);
        let dir = directory_start(&probe) as u32;
        let (zipped, data) = build(if at_directory { dir } else { 0 });
        let mut archive = Archive::open(&zipped).expect("opens normally");
        assert_eq!(archive.names(), ["a.xml", "b.xml"]);
        assert_eq!(archive.read("a.xml").unwrap().unwrap(), data);
    }
    // And one that is walked, in the comment after the real end record: the
    // reader tries it first and falls back, and the walk is bounded by the
    // headers that are there, not by the 60,000.
    let mut zipped = zip_of(3);
    let stray = eocd(60_000, 60_000, 0, 0);
    let end = zipped.len() - 2;
    zipped[end..].copy_from_slice(&(stray.len() as u16).to_le_bytes());
    zipped.extend_from_slice(&stray);
    assert_eq!(Archive::open(&zipped).unwrap().names().len(), 3);
}

#[test]
fn an_end_record_that_only_claims_many_entries_is_not_believed() {
    // No directory is there, so there is nothing for the reader to spend time
    // on: the file is damaged, not too large.
    for bytes in [
        eocd(60_000, 60_000, 0, 0),
        eocd(65_535, 65_535, 0, 0),
        with_zip64(&zip_of(1), 11_000_000, (0xFFFF, 0, 0), 0),
    ] {
        let err = Archive::open(&bytes).err().expect("not a zip file");
        assert!(matches!(err, Error::Damaged(_)), "{err:?}");
    }
}

#[test]
fn the_count_the_reader_loops_over_is_the_one_that_is_walked() {
    // The reader loops over the count at +8, not the one at +10. A real
    // directory of more than the cap, with +10 saying 1, is refused.
    let mut zipped = zip_of(MAX_ENTRIES + 1);
    let end = zipped.len() - 22;
    let dir = directory_start(&zipped) as u32;
    let size = (end as u32) - dir;
    zipped[end..].copy_from_slice(&eocd(65_535, 1, size, dir));
    assert_too_large(&zipped);
    // One real header, +8 saying 65,535: the reader reads it, then stops at
    // the end of the directory. The walk sees one header, so the file is not
    // refused for its size; it is damaged for the missing ones.
    let mut zipped = zip_of(1);
    let end = zipped.len() - 22;
    let dir = directory_start(&zipped) as u32;
    zipped[end..].copy_from_slice(&eocd(65_535, 1, end as u32 - dir, dir));
    let err = Archive::open(&zipped).err().expect("damaged");
    assert!(matches!(err, Error::Damaged(_)), "{err:?}");
    // With +10 at zero the reader checks nothing and reads from the end
    // record; the headers are not there.
    let mut zipped = zip_of(1);
    let end = zipped.len() - 22;
    zipped[end..].copy_from_slice(&eocd(65_535, 0, 0, 0));
    let err = Archive::open(&zipped).err().expect("damaged");
    assert!(matches!(err, Error::Damaged(_)), "{err:?}");
}

#[test]
fn a_real_directory_over_the_cap_is_refused_before_the_reader() {
    assert_too_large(&zip_of(MAX_ENTRIES + 1));
    // Under ZIP64, with each of the markers that sends the reader there (a
    // count or an offset of all ones), and with data in front of the file that
    // moves every offset.
    for markers in [
        (0xFFFF, 0, 0),
        (5, 0, 0xFFFF_FFFF),
        (5, 0xFFFF_FFFF, 0xFFFF_FFFF),
    ] {
        for prefix in [0, 100] {
            let zipped = zip_of(MAX_ENTRIES + 1);
            let bytes = with_zip64(&zipped, MAX_ENTRIES as u64 + 1, markers, prefix);
            assert_too_large(&bytes);
        }
    }
}

#[test]
fn a_size_of_all_ones_alone_does_not_send_the_reader_to_zip64() {
    // The reader goes to the ZIP64 records only for a count or an offset of
    // all ones, so here it reads the five headers the short record declares.
    let zipped = zip_of(MAX_ENTRIES + 1);
    let bytes = with_zip64(&zipped, MAX_ENTRIES as u64 + 1, (5, 0xFFFF_FFFF, 0), 0);
    assert_eq!(Archive::open(&bytes).unwrap().names().len(), 5);
}

#[test]
fn a_zip64_file_within_the_cap_opens() {
    let zipped = zip_of(50);
    let bytes = with_zip64(&zipped, 50, (0xFFFF, 0, 0xFFFF_FFFF), 100);
    assert_eq!(Archive::open(&bytes).unwrap().names().len(), 50);
}

#[test]
fn an_earlier_end_record_the_reader_falls_back_to_is_walked() {
    // The reader tries each end record from the last to the first. The last
    // one here points past the end of the file, so the reader cannot use it
    // and falls back to the real one before it.
    let mut bytes = zip_of(MAX_ENTRIES + 1);
    bytes.extend_from_slice(&[0u8; 7]);
    bytes.extend_from_slice(&eocd(1, 1, 0, 0xFFFF_FFF0));
    assert_too_large(&bytes);
}

#[test]
fn many_end_records_over_one_directory_are_refused_by_the_total() {
    // 5,000 headers is within the cap, but each of 64 end records that claim
    // one more than there is makes the reader read them all and fail, then
    // fall back, so it would read them 65 times.
    let mut bytes = zip_of(5_000);
    let dir = directory_start(&bytes) as u32;
    let size = bytes.len() as u32 - 22 - dir;
    assert_eq!(Archive::open(&bytes).unwrap().names().len(), 5_000);
    for _ in 0..64 {
        bytes.extend_from_slice(&eocd(5_001, 5_001, size, dir));
    }
    let start = std::time::Instant::now();
    assert_too_large(&bytes);
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
}

#[test]
fn end_record_comments_are_charged() {
    // The reader copies each end record's comment, up to 64 KiB, before it
    // looks at the record. 20,000 records packed together, each with the
    // longest comment, would make it copy over a gigabyte.
    let mut one = eocd(1, 1, 0, 0xFFFF_FFF0);
    one[20..22].copy_from_slice(&u16::MAX.to_le_bytes());
    let bytes = one.repeat(20_000);
    let start = std::time::Instant::now();
    assert_too_large(&bytes);
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
}

#[test]
fn zip64_records_the_reader_copies_before_it_rejects_them_are_charged() {
    // The reader copies the `size - 44` bytes that a ZIP64 record says it
    // has before it checks the record against the locator. A run of 20,000
    // records, each saying it reaches nearly to the locator, is a lot of
    // copying from one small file.
    let hits = 20_000usize;
    let locator = hits * 12;
    let mut bytes = Vec::new();
    for i in 0..hits {
        bytes.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
        let size = ((locator - i * 12) as u64).saturating_sub(13);
        bytes.extend_from_slice(&size.to_le_bytes());
    }
    bytes.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u64.to_le_bytes());
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&eocd(0xFFFF, 0xFFFF, 0, 0));
    let start = std::time::Instant::now();
    assert_too_large(&bytes);
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
}

#[test]
fn a_zip64_record_that_makes_the_reader_reserve_room_for_many_entries_is_refused() {
    // The reader reserves room for the count a ZIP64 record declares when the
    // directory starts after that many bytes, however few headers are there.
    let files = MAX_ENTRIES as u64 + 1;
    // The reader wants the record to lie past the 46 bytes a header takes, for
    // each file, beyond the directory's offset.
    let record = 500_000usize;
    let mut bytes = vec![0u8; record];
    bytes.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
    bytes.extend_from_slice(&44u64.to_le_bytes());
    bytes.extend_from_slice(&45u16.to_le_bytes());
    bytes.extend_from_slice(&45u16.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&files.to_le_bytes());
    bytes.extend_from_slice(&files.to_le_bytes());
    bytes.extend_from_slice(&0u64.to_le_bytes());
    bytes.extend_from_slice(&files.to_le_bytes());
    bytes.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&(record as u64).to_le_bytes());
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&eocd(0xFFFF, 0xFFFF, 0, 0));
    assert_too_large(&bytes);
}
