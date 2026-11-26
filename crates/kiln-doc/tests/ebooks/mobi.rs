//! Tests of the MOBI reader.

use super::*;

// ---- MOBI ----

/// A PalmDB file holding `records`.
fn palm_db(records: &[Vec<u8>]) -> Vec<u8> {
    let n = records.len();
    let mut out = vec![0u8; 78];
    out[..4].copy_from_slice(b"Test");
    out[60..64].copy_from_slice(b"BOOK");
    out[64..68].copy_from_slice(b"MOBI");
    out[76..78].copy_from_slice(&(n as u16).to_be_bytes());
    let mut offset = 78 + 8 * n + 2;
    for (i, r) in records.iter().enumerate() {
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&[0, 0, 0, i as u8]);
        offset += r.len();
    }
    out.extend_from_slice(&[0, 0]);
    for r in records {
        out.extend_from_slice(r);
    }
    out
}

#[derive(Clone)]
struct Head {
    compression: u16,
    text_records: u16,
    encryption: u16,
    version: u32,
    encoding: u32,
    first_image: u32,
    extra_flags: u16,
    huff: (u32, u32),
}

impl Default for Head {
    fn default() -> Self {
        Head {
            compression: 1,
            text_records: 1,
            encryption: 0,
            version: 6,
            encoding: 65001,
            first_image: 0xFFFF_FFFF,
            extra_flags: 0,
            huff: (0, 0),
        }
    }
}

/// Record 0: the PalmDOC header and a 232 byte MOBI header.
fn record0(h: &Head) -> Vec<u8> {
    let mut r = vec![0u8; 16 + 232];
    r[0..2].copy_from_slice(&h.compression.to_be_bytes());
    r[8..10].copy_from_slice(&h.text_records.to_be_bytes());
    r[10..12].copy_from_slice(&4096u16.to_be_bytes());
    r[12..14].copy_from_slice(&h.encryption.to_be_bytes());
    r[16..20].copy_from_slice(b"MOBI");
    r[20..24].copy_from_slice(&232u32.to_be_bytes());
    r[28..32].copy_from_slice(&h.encoding.to_be_bytes());
    r[36..40].copy_from_slice(&h.version.to_be_bytes());
    r[0x6C..0x70].copy_from_slice(&h.first_image.to_be_bytes());
    r[0x70..0x74].copy_from_slice(&h.huff.0.to_be_bytes());
    r[0x74..0x78].copy_from_slice(&h.huff.1.to_be_bytes());
    r[0xF2..0xF4].copy_from_slice(&h.extra_flags.to_be_bytes());
    r
}

fn mobi_of(markup: &[u8]) -> Vec<u8> {
    palm_db(&[record0(&Head::default()), markup.to_vec()])
}

fn read_mobi(bytes: &[u8]) -> Document {
    read_ext(bytes, "mobi")
}

#[test]
fn mobi_markup_is_read_as_html() {
    let doc = read_mobi(&mobi_of(
        b"<html><head><title>T</title></head><body><h1>Head</h1><p>One <b>two</b></p><mbp:pagebreak/><p>Three</p></body></html>",
    ));
    assert_eq!(blocks_text(&doc.blocks), "Head|One two|<PB>|Three|");
}

#[test]
fn mobi_offsets_past_end_is_damaged() {
    let good = mobi_of(b"<p>x</p>");
    // The second record starts past the end of the file.
    let mut bad = good.clone();
    let at = 78 + 8;
    bad[at..at + 4].copy_from_slice(&(good.len() as u32 + 100).to_be_bytes());
    assert!(matches!(
        read(&bad, "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    // The offsets go backwards.
    let mut back = good.clone();
    let first = u32::from_be_bytes(back[78..82].try_into().unwrap());
    back[at..at + 4].copy_from_slice(&(first - 1).to_be_bytes());
    assert!(matches!(
        read(&back, "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    // The list claims more records than the file can hold.
    let mut many = good.clone();
    many[76..78].copy_from_slice(&5000u16.to_be_bytes());
    assert!(matches!(
        read(&many, "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    // The file stops inside the record list, and inside the header.
    assert!(matches!(
        read(&good[..90], "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    assert!(matches!(
        read(&good[..40], "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    // Record 0 is too short for its own header.
    let short = palm_db(&[
        record0(&Head::default())[..40].to_vec(),
        b"<p>x</p>".to_vec(),
    ]);
    assert!(matches!(
        read(&short, "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    // The text records are not all there.
    let mut head = Head::default();
    head.text_records = 3;
    let missing = palm_db(&[record0(&head), b"<p>x</p>".to_vec()]);
    assert!(matches!(
        read(&missing, "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
}

#[test]
fn mobi_encrypted_is_protected() {
    for encryption in [1u16, 2] {
        let mut head = Head::default();
        head.encryption = encryption;
        let bytes = palm_db(&[record0(&head), b"<p>x</p>".to_vec()]);
        assert!(matches!(
            read(&bytes, "mobi", None, &no_cancel),
            Err(Error::Protected)
        ));
    }
}

#[test]
fn kf8_only_is_unsupported_and_a_mobi6_part_before_a_kf8_part_is_read() {
    let mut kf8 = Head::default();
    kf8.version = 8;
    let only = palm_db(&[record0(&kf8), b"<p>x</p>".to_vec()]);
    assert!(matches!(
        read(&only, "mobi", None, &no_cancel),
        Err(Error::Unsupported(_))
    ));
    let both = palm_db(&[
        record0(&Head::default()),
        b"<p>the old part</p>".to_vec(),
        b"BOUNDARY".to_vec(),
        record0(&kf8),
        b"<p>the new part</p>".to_vec(),
    ]);
    assert_eq!(blocks_text(&read_mobi(&both).blocks), "the old part|");
}

/// A hand-checked PalmDOC record: three literal bytes, a copy of three bytes
/// from three back (0x8018: distance 3, length 3), a space and `A` in one
/// byte (0xC1), and a run of three literal bytes (0x03).
const LZ77_RECORD: [u8; 10] = [b'a', b'b', b'c', 0x80, 0x18, 0xC1, 0x03, b'x', b'y', b'z'];

#[test]
fn palmdoc_lz77_known_vector() {
    let mut head = Head::default();
    head.compression = 2;
    let bytes = palm_db(&[record0(&head), LZ77_RECORD.to_vec()]);
    let doc = read_mobi(&bytes);
    assert_eq!(blocks_text(&doc.blocks), "abcabc Axyz|");
}

#[test]
fn palmdoc_with_bad_back_references_is_damaged() {
    let mut head = Head::default();
    head.compression = 2;
    // A copy from before the start of the output.
    let bytes = palm_db(&[record0(&head), vec![b'a', 0x80, 0x18]]);
    assert!(matches!(
        read(&bytes, "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    // A literal run that goes past the end of the record.
    let bytes = palm_db(&[record0(&head), vec![0x05, b'a']]);
    assert!(matches!(
        read(&bytes, "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    // A copy whose second byte is missing.
    let bytes = palm_db(&[record0(&head), vec![b'a', 0x80]]);
    assert!(matches!(
        read(&bytes, "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
}

#[test]
fn trailing_entries_are_stripped_as_the_flags_say() {
    let mut head = Head::default();
    head.extra_flags = 0b11;
    let mut record = b"<p>Hi</p>".to_vec();
    // A multibyte entry of two bytes: its last byte holds (2 - 1) in the low
    // two bits. Then a three byte entry of the next kind, whose last byte
    // holds its own size with the high bit set.
    record.extend_from_slice(&[0xE2, 0x01]);
    record.extend_from_slice(&[0x11, 0x22, 0x83]);
    let bytes = palm_db(&[record0(&head), record]);
    assert_eq!(blocks_text(&read_mobi(&bytes).blocks), "Hi|");
    // Flags with no bits set strip nothing.
    let bytes = palm_db(&[record0(&Head::default()), b"<p>Hi</p>".to_vec()]);
    assert_eq!(blocks_text(&read_mobi(&bytes).blocks), "Hi|");
    // A trailing entry larger than the record is damaged.
    let mut huge = Head::default();
    huge.extra_flags = 0b10;
    let bytes = palm_db(&[record0(&huge), vec![b'a', 0xFF]]);
    assert!(matches!(
        read(&bytes, "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
}

#[test]
fn text_encoding_comes_from_the_header() {
    let mut head = Head::default();
    head.encoding = 1252;
    let bytes = palm_db(&[record0(&head), b"<p>caf\xE9</p>".to_vec()]);
    assert_eq!(blocks_text(&read_mobi(&bytes).blocks), "caf\u{e9}|");
    let bytes = palm_db(&[
        record0(&Head::default()),
        "<p>caf\u{e9}</p>".as_bytes().to_vec(),
    ]);
    assert_eq!(blocks_text(&read_mobi(&bytes).blocks), "caf\u{e9}|");
}

#[test]
fn text_records_are_joined() {
    let mut head = Head::default();
    head.text_records = 2;
    let bytes = palm_db(&[
        record0(&head),
        b"<p>one</p><p>tw".to_vec(),
        b"o</p>".to_vec(),
    ]);
    assert_eq!(blocks_text(&read_mobi(&bytes).blocks), "one|two|");
}

#[test]
fn filepos_links_become_anchors() {
    let mut markup =
        String::from("<p><a filepos=0000000000>go</a></p><p>skip</p><h1>Here</h1><p>end</p>");
    let at = markup.find("<h1>").unwrap();
    markup = markup.replacen("0000000000", &format!("{at:010}"), 1);
    let doc = read_mobi(&mobi_of(markup.as_bytes()));
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks)
    };
    let Inline::Link { href, .. } = &content[0] else {
        panic!("{content:?}")
    };
    let Some(Block::Heading { id: Some(id), .. }) = doc
        .blocks
        .iter()
        .find(|b| matches!(b, Block::Heading { .. }))
    else {
        panic!("{:?}", doc.blocks)
    };
    assert_eq!(href, &format!("#{id}"));
    // Nothing is left of the anchors but the heading's id: no empty paragraph.
    assert_eq!(blocks_text(&doc.blocks), "go|skip|Here|end|");
}

#[test]
fn images_come_from_records_after_the_first_image_index() {
    let mut head = Head::default();
    head.first_image = 2;
    let bytes = palm_db(&[
        record0(&head),
        b"<p>see <img recindex=\"00002\" alt=\"two\"/> and <img recindex=\"00009\" alt=\"gone\"/></p>"
            .to_vec(),
        b"not a picture".to_vec(),
        tiny_png(),
    ]);
    let doc = read_mobi(&bytes);
    assert_eq!(doc.media.items().len(), 1);
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!()
    };
    assert!(content
        .iter()
        .any(|i| matches!(i, Inline::Image { alt, .. } if alt == "two")));
    assert_eq!(blocks_text(&doc.blocks), "see two and gone|");
}

#[test]
fn exth_gives_the_title_and_author() {
    let mut rec0 = record0(&Head::default());
    // EXTH flag, then an EXTH block after the MOBI header.
    rec0[0x80..0x84].copy_from_slice(&0x40u32.to_be_bytes());
    let mut exth = b"EXTH".to_vec();
    let items: [(u32, &[u8]); 2] = [(100, b"Ada Lovelace"), (503, b"A Better Title")];
    let len: usize = 12 + items.iter().map(|(_, v)| 8 + v.len()).sum::<usize>();
    exth.extend_from_slice(&(len as u32).to_be_bytes());
    exth.extend_from_slice(&(items.len() as u32).to_be_bytes());
    for (ty, value) in items {
        exth.extend_from_slice(&ty.to_be_bytes());
        exth.extend_from_slice(&(8 + value.len() as u32).to_be_bytes());
        exth.extend_from_slice(value);
    }
    rec0.extend_from_slice(&exth);
    let doc = read_mobi(&palm_db(&[rec0, b"<p>x</p>".to_vec()]));
    assert_eq!(doc.meta.title.as_deref(), Some("A Better Title"));
    assert_eq!(doc.meta.authors, ["Ada Lovelace"]);
}

/// The two tables of a HUFF/CDIC book whose codes are all eight bits long:
/// the code `c` names dictionary entry `255 - c`. Entry `r` of `entries` is
/// dictionary entry `r`, and the dictionary holds `entries.len()` of them.
fn huff_records(entries: &[(Vec<u8>, bool)]) -> (Vec<u8>, Vec<u8>) {
    let mut huff = b"HUFF\0\0\0\x18".to_vec();
    huff.extend_from_slice(&24u32.to_be_bytes());
    huff.extend_from_slice(&(24u32 + 1024).to_be_bytes());
    huff.extend_from_slice(&[0u8; 8]);
    for _ in 0..256 {
        huff.extend_from_slice(&((255u32 << 8) | 0x80 | 8).to_be_bytes());
    }
    huff.extend_from_slice(&[0u8; 64 * 4]);
    let n = entries.len();
    let mut cdic = b"CDIC\0\0\0\x10".to_vec();
    cdic.extend_from_slice(&(n as u32).to_be_bytes());
    cdic.extend_from_slice(&8u32.to_be_bytes());
    let mut slices = Vec::new();
    let mut offsets = Vec::new();
    for (bytes, literal) in entries {
        offsets.push((2 * n + slices.len()) as u16);
        let flag = if *literal { 0x8000u16 } else { 0 };
        slices.extend_from_slice(&(bytes.len() as u16 | flag).to_be_bytes());
        slices.extend_from_slice(bytes);
    }
    for o in offsets {
        cdic.extend_from_slice(&o.to_be_bytes());
    }
    cdic.extend_from_slice(&slices);
    (huff, cdic)
}

fn huff_book(entries: &[(Vec<u8>, bool)], stream: &[u8]) -> Vec<u8> {
    let (huff, cdic) = huff_records(entries);
    let mut head = Head::default();
    head.compression = 17480;
    head.huff = (2, 2);
    palm_db(&[record0(&head), stream.to_vec(), huff, cdic])
}

fn dictionary(known: &[(usize, &[u8], bool)], len: usize) -> Vec<(Vec<u8>, bool)> {
    let mut entries = vec![(Vec::new(), true); len];
    for (r, bytes, literal) in known {
        entries[*r] = (bytes.to_vec(), *literal);
    }
    entries
}

#[test]
fn mobi_huff_cdic_text_is_decoded() {
    // Code 0 is entry 255, code 1 entry 254, code 2 entry 253. Entry 253 is
    // itself coded: it holds the codes 0 and 1.
    let entries = dictionary(
        &[
            (255, b"<p>Hello", true),
            (254, b" world</p>", true),
            (253, &[0x00, 0x01], false),
        ],
        256,
    );
    let doc = read_mobi(&huff_book(&entries, &[0x00, 0x01, 0x02]));
    assert_eq!(blocks_text(&doc.blocks), "Hello world|Hello world|");
}

#[test]
fn mobi_huff_out_of_range_is_damaged() {
    // The dictionary has 100 entries, and code 0 names entry 255.
    let entries = dictionary(&[(5, b"x", true)], 100);
    let bytes = huff_book(&entries, &[0x00, 0x01]);
    assert!(matches!(
        read(&bytes, "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    // The HUFF table's offsets point past its end.
    let (mut huff, cdic) = huff_records(&dictionary(&[], 256));
    huff[8..12].copy_from_slice(&5000u32.to_be_bytes());
    let mut head = Head::default();
    head.compression = 17480;
    head.huff = (2, 2);
    let bytes = palm_db(&[record0(&head), vec![0, 1], huff, cdic.clone()]);
    assert!(matches!(
        read(&bytes, "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    // The HUFF records are not where the header says.
    head.huff = (40, 2);
    let (huff, cdic) = huff_records(&dictionary(&[], 256));
    let bytes = palm_db(&[record0(&head), vec![0, 1], huff, cdic]);
    assert!(matches!(
        read(&bytes, "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
}

#[test]
fn mobi_huff_entries_that_refer_to_themselves_are_damaged() {
    // Entry 255 is coded, and its codes name itself.
    let entries = dictionary(&[(255, &[0x00], false)], 256);
    let bytes = huff_book(&entries, &[0x00, 0x00]);
    assert!(matches!(
        read(&bytes, "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
}

#[test]
fn plain_palmdoc_text_without_a_mobi_header_is_read() {
    let mut rec0 = vec![0u8; 16];
    rec0[1] = 1;
    rec0[8..10].copy_from_slice(&1u16.to_be_bytes());
    let mut bytes = palm_db(&[rec0, b"first line\nsecond line".to_vec()]);
    bytes[60..68].copy_from_slice(b"TEXtREAd");
    assert_eq!(
        blocks_text(&read_mobi(&bytes).blocks),
        "first line|second line|"
    );
}

#[test]
fn a_file_that_is_not_palmdb_is_damaged() {
    assert!(matches!(
        read(b"hello", "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    let mut bytes = mobi_of(b"<p>x</p>");
    bytes[60..68].copy_from_slice(b"WHATEVER");
    assert!(matches!(
        read(&bytes, "mobi", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
}
