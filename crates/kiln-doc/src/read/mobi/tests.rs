//! Tests of the caps, the cancel poll and the decompressors, which need the
//! crate-private entry point and functions.

use std::cell::Cell;

use super::*;

/// A PalmDB file of the given records, with the MOBI type and creator.
fn palm_db(records: &[Vec<u8>]) -> Vec<u8> {
    let n = records.len();
    let mut out = vec![0u8; 78];
    out[60..68].copy_from_slice(b"BOOKMOBI");
    out[76..78].copy_from_slice(&(n as u16).to_be_bytes());
    let mut offset = 78 + 8 * n + 2;
    for r in records {
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&[0; 4]);
        offset += r.len();
    }
    out.extend_from_slice(&[0, 0]);
    for r in records {
        out.extend_from_slice(r);
    }
    out
}

/// Record 0 with a MOBI header, uncompressed UTF-8 text in `text_records`
/// records.
fn record0(text_records: u16) -> Vec<u8> {
    let mut r = vec![0u8; 16 + 232];
    r[0..2].copy_from_slice(&1u16.to_be_bytes());
    r[8..10].copy_from_slice(&text_records.to_be_bytes());
    r[16..20].copy_from_slice(b"MOBI");
    r[20..24].copy_from_slice(&232u32.to_be_bytes());
    r[28..32].copy_from_slice(&65001u32.to_be_bytes());
    r[36..40].copy_from_slice(&6u32.to_be_bytes());
    r[0x6C..0x70].copy_from_slice(&u32::MAX.to_be_bytes());
    r
}

fn book(parts: &[&str]) -> Vec<u8> {
    let mut records = vec![record0(parts.len() as u16)];
    records.extend(parts.iter().map(|p| p.as_bytes().to_vec()));
    palm_db(&records)
}

fn caps() -> Caps {
    Caps {
        blocks: 1000,
        cells: 1000,
        media: 1 << 20,
        records: 100,
        text: 1 << 20,
    }
}

fn read(bytes: &[u8], caps: Caps) -> Result<Document> {
    read_mobi_with(bytes, &|| false, caps)
}

#[test]
fn the_record_cap_stops_the_read_at_the_cap() {
    let parts = ["<p>a</p>"; 5];
    let bytes = book(&parts);
    let at = |records| Caps { records, ..caps() };
    assert!(read(&bytes, at(5)).is_ok());
    assert!(matches!(read(&bytes, at(4)), Err(Error::TooLarge(_))));
}

#[test]
fn the_text_cap_counts_the_decompressed_text() {
    let bytes = book(&["<p>abcd</p>", "<p>efgh</p>"]);
    let at = |text| Caps { text, ..caps() };
    assert!(read(&bytes, at(22)).is_ok());
    assert!(matches!(read(&bytes, at(21)), Err(Error::TooLarge(_))));
}

#[test]
fn a_record_that_expands_past_its_cap_is_too_large() {
    // A copy of ten bytes from one back, repeated, grows without bound.
    let mut input = vec![b'a'];
    input.extend(std::iter::repeat_n([0x80u8, 0x0F], 20_000).flatten());
    assert!(matches!(
        palmdoc::decompress(&input, 1000),
        Err(Error::TooLarge(_))
    ));
    assert!(palmdoc::decompress(&input, 1 << 20).is_ok());
}

#[test]
fn the_block_cap_applies_to_the_whole_book() {
    let bytes = book(&["<p>a</p><p>b</p>", "<p>c</p><p>d</p>"]);
    let at = |blocks| Caps { blocks, ..caps() };
    assert!(read(&bytes, at(4)).is_ok());
    assert!(matches!(read(&bytes, at(3)), Err(Error::TooLarge(_))));
}

#[test]
fn palmdoc_lz77_known_vector_decompresses_to_its_text() {
    // Three literals, a copy of three bytes from three back, a space and `A`
    // in one byte, and a run of three literals.
    let record = [b'a', b'b', b'c', 0x80, 0x18, 0xC1, 0x03, b'x', b'y', b'z'];
    assert_eq!(
        palmdoc::decompress(&record, 100).unwrap(),
        b"abcabc Axyz".to_vec()
    );
    // An overlapping copy repeats what it has just written: `a`, then a copy
    // of three from one back.
    assert_eq!(
        palmdoc::decompress(&[b'a', 0x80, 0x08], 100).unwrap(),
        b"aaaa".to_vec()
    );
}

#[test]
fn trailing_entries_are_cut_as_the_flags_say() {
    // No flags: nothing is cut.
    assert_eq!(strip_trailing(b"text", 0).unwrap(), b"text");
    // Bit 0 only: the last byte's low two bits give size - 1.
    assert_eq!(strip_trailing(b"text\xAA\x01", 1).unwrap(), b"text");
    // Bit 1: one byte of size, with the high bit set, that counts itself.
    assert_eq!(strip_trailing(b"text\x41\x42\x83", 2).unwrap(), b"text");
    // Two bytes of size, the higher seven bits first, the flag on the first:
    // 0x81 0x02 is 130.
    let mut record = b"text".to_vec();
    record.extend(std::iter::repeat_n(b'x', 128));
    record.extend_from_slice(&[0x81, 0x02]);
    assert_eq!(strip_trailing(&record, 2).unwrap(), b"text");
    // Both kinds: the size entry first, then the multibyte one before it.
    assert_eq!(
        strip_trailing(b"text\xE2\x01\x41\x42\x83", 3).unwrap(),
        b"text"
    );
    // Entries bigger than the record are damaged.
    assert!(matches!(
        strip_trailing(b"ab\xFF", 2),
        Err(Error::Damaged(_))
    ));
    assert!(matches!(strip_trailing(b"", 1), Err(Error::Damaged(_))));
    assert!(matches!(strip_trailing(b"", 2), Err(Error::Damaged(_))));
}

#[test]
fn cancel_is_polled_before_the_header_and_before_each_text_record() {
    let parts = ["<p>a</p>"; 4];
    let bytes = book(&parts);
    let run = |n: usize| {
        let calls = Cell::new(0usize);
        let cancel = || {
            calls.set(calls.get() + 1);
            calls.get() >= n
        };
        (read_mobi_with(&bytes, &cancel, caps()), calls.get())
    };
    for n in 1..=5 {
        let (result, calls) = run(n);
        assert!(matches!(result, Err(Error::Cancelled)), "{n}");
        assert_eq!(calls, n);
    }
    let (result, calls) = run(usize::MAX);
    assert_eq!(result.unwrap().blocks.len(), 4);
    assert_eq!(calls, 1 + 4);
}

#[test]
fn the_markup_rewrite_places_anchors_and_leaves_other_text_alone() {
    let raw =
        b"<p><a filepos=0000000020>x</a></p><h1>H</h1><mbp:pagebreak/><img recindex=\"00007\"/>";
    let out = markup::prepare(raw, true);
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("href=\"#filepos20\""), "{out}");
    assert!(out.contains("<a id=\"filepos20\"></a>"), "{out}");
    assert!(out.contains("<div style=\"page-break-after:always\"></div>"));
    assert!(out.contains("src=\"mobirec:7\""), "{out}");
    // Markup with none of those is unchanged.
    let plain = b"<p>caf\xC3\xA9 <b>x</b></p>";
    assert_eq!(markup::prepare(plain, true), plain.to_vec());
}

#[test]
fn folding_many_anchor_paragraphs_is_one_pass() {
    use crate::model::{Block, Inline};
    let anchor = |n: usize| Block::Paragraph {
        content: vec![Inline::Anchor(format!("a{n}"))],
        align: Default::default(),
    };
    let plain = Block::Paragraph {
        content: vec![Inline::Text {
            text: "x".into(),
            style: Default::default(),
        }],
        align: Default::default(),
    };
    let mut blocks: Vec<Block> = (0..300_000)
        .flat_map(|n| [anchor(n), plain.clone()])
        .collect();
    let start = std::time::Instant::now();
    super::markup::fold_anchors(&mut blocks);
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(blocks.len(), 300_000);
    let Block::Paragraph { content, .. } = &blocks[7] else {
        panic!()
    };
    assert_eq!(content.len(), 2);
    assert_eq!(content[0], Inline::Anchor("a7".into()));
}
