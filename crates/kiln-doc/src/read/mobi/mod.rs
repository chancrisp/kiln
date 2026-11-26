//! MOBI 6 (the PalmDOC family), read from the PalmDB record list.
//!
//! The file is a list of records. Record 0 holds the PalmDOC header, the MOBI
//! header and the EXTH block with the title and author; the text records
//! follow it, then the pictures. Every offset and length is checked before it
//! is used to slice. The text is decompressed (none, PalmDOC LZ77 or
//! HUFF/CDIC), decoded as the header says, and read as HTML. A file with only
//! a KF8 (version 8) part is `Unsupported`; a MOBI 6 part that a KF8 part
//! follows is read as it is.

mod huff;
mod markup;
mod palmdoc;
#[cfg(test)]
mod tests;

use super::html::read_html_with;
use super::{check_limits, txt};
use crate::error::{Error, Result};
use crate::limits::{
    MAX_BLOCKS, MAX_MEDIA_BYTES, MAX_MOBI_RECORDS, MAX_MOBI_TEXT, MAX_TABLE_CELLS,
};
use crate::model::{Document, Meta};
use crate::text::decode_with_codepage;
use huff::Huff;

/// Largest decompressed size of one text record, in bytes. A record is
/// 4,096 bytes in a book that follows the format.
const MAX_RECORD_TEXT: usize = 64 * 1024;

/// The caps that the reader stops at.
#[derive(Clone, Copy)]
pub(crate) struct Caps {
    pub(crate) blocks: usize,
    pub(crate) cells: usize,
    pub(crate) media: u64,
    pub(crate) records: usize,
    pub(crate) text: u64,
}

/// Reads a MOBI file. `cancel` is polled before each text record and while
/// the markup is read.
pub fn read_mobi(bytes: &[u8], cancel: &dyn Fn() -> bool) -> Result<Document> {
    let caps = Caps {
        blocks: MAX_BLOCKS,
        cells: MAX_TABLE_CELLS,
        media: MAX_MEDIA_BYTES,
        records: MAX_MOBI_RECORDS,
        text: MAX_MOBI_TEXT,
    };
    read_mobi_with(bytes, cancel, caps)
}

fn damaged(what: &str) -> Error {
    Error::Damaged(format!("the MOBI file is damaged: {what}"))
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(bytes.try_into().ok()?))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

/// The record list of a PalmDB file.
struct Palm<'a> {
    data: &'a [u8],
    offsets: Vec<usize>,
}

impl<'a> Palm<'a> {
    fn parse(data: &'a [u8]) -> Result<Palm<'a>> {
        if data.len() < 78 {
            return Err(damaged("it is too short"));
        }
        if !matches!(&data[60..68], b"BOOKMOBI" | b"TEXtREAd") {
            return Err(damaged("it is not a MOBI or PalmDOC book"));
        }
        let count = usize::from(be16(data, 76).ok_or_else(|| damaged("it is too short"))?);
        let list_end = 78 + 8 * count;
        if count == 0 || list_end > data.len() {
            return Err(damaged("the record list does not fit in the file"));
        }
        let mut offsets = Vec::with_capacity(count);
        let mut last = list_end;
        for i in 0..count {
            let off = be32(data, 78 + 8 * i).ok_or_else(|| damaged("the record list"))? as usize;
            if off < last || off > data.len() {
                return Err(damaged("a record lies outside the file"));
            }
            last = off;
            offsets.push(off);
        }
        Ok(Palm { data, offsets })
    }

    fn len(&self) -> usize {
        self.offsets.len()
    }

    fn record(&self, i: usize) -> Option<&'a [u8]> {
        let start = *self.offsets.get(i)?;
        let end = self.offsets.get(i + 1).copied().unwrap_or(self.data.len());
        self.data.get(start..end)
    }
}

/// What record 0 says.
struct Header {
    compression: u16,
    text_records: usize,
    encoding: u32,
    first_image: Option<usize>,
    huff: (usize, usize),
    extra_flags: u16,
    meta: Meta,
    /// Whether there is a MOBI header, or just the PalmDOC one.
    mobi: bool,
}

fn exth_text(data: &[u8], encoding: u32) -> String {
    let text = if encoding == 65001 {
        String::from_utf8_lossy(data).into_owned()
    } else {
        decode_with_codepage(data, encoding)
    };
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_header(rec0: &[u8]) -> Result<Header> {
    if rec0.len() < 16 {
        return Err(damaged("the header record is too short"));
    }
    let compression = be16(rec0, 0).unwrap_or(0);
    let text_records = usize::from(be16(rec0, 8).unwrap_or(0));
    let encryption = be16(rec0, 12).unwrap_or(0);
    if encryption != 0 {
        return Err(Error::Protected);
    }
    let mut header = Header {
        compression,
        text_records,
        encoding: 1252,
        first_image: None,
        huff: (0, 0),
        extra_flags: 0,
        meta: Meta::default(),
        mobi: false,
    };
    if rec0.get(16..20) != Some(b"MOBI") {
        return Ok(header);
    }
    header.mobi = true;
    let length = be32(rec0, 20).ok_or_else(|| damaged("the header record is too short"))? as usize;
    if length < 24 || length > rec0.len() - 16 {
        return Err(damaged("the MOBI header does not fit in its record"));
    }
    // Fields that lie past the header's own length are absent.
    let end = 16 + length;
    let field = |at: usize| (at + 4 <= end).then(|| be32(rec0, at)).flatten();
    header.encoding = field(28).unwrap_or(1252);
    if field(36).is_some_and(|v| v >= 8) {
        return Err(Error::Unsupported(
            "KF8 books (the file has no MOBI 6 part)".into(),
        ));
    }
    header.first_image = field(0x6C).filter(|&v| v != u32::MAX).map(|v| v as usize);
    header.huff = (
        field(0x70).unwrap_or(0) as usize,
        field(0x74).unwrap_or(0) as usize,
    );
    if length >= 0xE4 {
        if let Some(flags) = be16(rec0, 0xF2).filter(|_| 0xF4 <= end) {
            header.extra_flags = flags;
        }
    }

    // The full name, then the EXTH block, which may say more.
    if let (Some(at), Some(len)) = (field(0x54), field(0x58)) {
        let (at, len) = (at as usize, len as usize);
        if len > 0 && len <= 1024 {
            if let Some(name) = at.checked_add(len).and_then(|e| rec0.get(at..e)) {
                let name = exth_text(name, header.encoding);
                if !name.is_empty() {
                    header.meta.title = Some(name);
                }
            }
        }
    }
    if field(0x80).is_some_and(|f| f & 0x40 != 0) && rec0.get(end..end + 4) == Some(b"EXTH") {
        let count = be32(rec0, end + 8).unwrap_or(0) as usize;
        let mut at = end + 12;
        for _ in 0..count {
            let (Some(kind), Some(len)) = (be32(rec0, at), be32(rec0, at + 4)) else {
                break;
            };
            let len = len as usize;
            if len < 8 {
                break;
            }
            let Some(value) = at.checked_add(len).and_then(|e| rec0.get(at + 8..e)) else {
                break;
            };
            let text = exth_text(value, header.encoding);
            if !text.is_empty() {
                match kind {
                    100 => header.meta.authors.push(text),
                    503 => header.meta.title = Some(text),
                    524 => header.meta.language = Some(text),
                    106 if header.meta.date.is_none() => header.meta.date = Some(text),
                    _ => {}
                }
            }
            at += len;
        }
    }
    Ok(header)
}

/// Cuts the trailing entries off a text record, as the extra data flags say.
/// Each set bit above the lowest stands for one entry whose size is a
/// variable-width number read backwards from the end of what is left; bit 0
/// stands for a multibyte overlap whose size is in the low two bits of the
/// last byte.
fn strip_trailing(record: &[u8], flags: u16) -> Result<&[u8]> {
    let mut end = record.len();
    for bit in 1..16 {
        if flags & (1 << bit) == 0 {
            continue;
        }
        let mut size = 0usize;
        let mut shift = 0;
        let mut at = end;
        loop {
            if at == 0 {
                return Err(damaged("a trailing entry has no size"));
            }
            at -= 1;
            let b = record[at];
            size |= usize::from(b & 0x7F) << shift;
            shift += 7;
            if b & 0x80 != 0 || shift >= 28 || at == 0 {
                break;
            }
        }
        if size > end {
            return Err(damaged("a trailing entry is longer than its record"));
        }
        end -= size;
    }
    if flags & 1 != 0 {
        let last = end
            .checked_sub(1)
            .map(|i| record[i])
            .ok_or_else(|| damaged("a trailing entry has no size"))?;
        let size = usize::from(last & 3) + 1;
        if size > end {
            return Err(damaged("a trailing entry is longer than its record"));
        }
        end -= size;
    }
    Ok(&record[..end])
}

/// Reads a MOBI file with the given caps, which tests make small.
pub(crate) fn read_mobi_with(
    bytes: &[u8],
    cancel: &dyn Fn() -> bool,
    caps: Caps,
) -> Result<Document> {
    if cancel() {
        return Err(Error::Cancelled);
    }
    let palm = Palm::parse(bytes)?;
    let rec0 = palm
        .record(0)
        .ok_or_else(|| damaged("there is no header"))?;
    let header = parse_header(rec0)?;
    if header.text_records > caps.records {
        return Err(Error::TooLarge("it holds too many text records"));
    }
    if header.text_records + 1 > palm.len() {
        return Err(damaged("the text records are not all in the file"));
    }

    let huff = match header.compression {
        1 | 2 => None,
        17480 => {
            let (first, count) = header.huff;
            let in_range = count >= 2 && first.checked_add(count).is_some_and(|e| e <= palm.len());
            if !in_range || count > 4096 {
                return Err(damaged("the compression tables are not in the file"));
            }
            let records: Vec<&[u8]> = (first..first + count)
                .map(|i| palm.record(i).ok_or_else(|| damaged("a table record")))
                .collect::<Result<_>>()?;
            Some(Huff::load(records[0], &records[1..])?)
        }
        other => {
            return Err(Error::Unsupported(format!(
                "MOBI text compression type {other}"
            )))
        }
    };

    let mut text: Vec<u8> = Vec::new();
    for i in 1..=header.text_records {
        if cancel() {
            return Err(Error::Cancelled);
        }
        let record = palm.record(i).ok_or_else(|| damaged("a text record"))?;
        let record = strip_trailing(record, header.extra_flags)?;
        let piece: std::borrow::Cow<'_, [u8]> = match (&huff, header.compression) {
            (Some(h), _) => h.unpack(record, MAX_RECORD_TEXT)?.into(),
            (None, 2) => palmdoc::decompress(record, MAX_RECORD_TEXT)?.into(),
            _ => record.into(),
        };
        if (text.len() + piece.len()) as u64 > caps.text {
            return Err(Error::TooLarge("it holds too much text"));
        }
        text.extend_from_slice(&piece);
    }

    let mut doc = Document {
        meta: header.meta,
        ..Document::default()
    };
    if !header.mobi {
        // A plain PalmDOC book: the text, one paragraph to a line.
        let plain = txt::read_txt(&text)?;
        doc.blocks = plain.blocks;
        check_limits(&doc, caps.blocks, caps.cells, caps.media)?;
        return Ok(doc);
    }

    let utf8 = header.encoding == 65001;
    let markup = markup::prepare(&text, utf8);
    drop(text);
    let markup = if utf8 {
        String::from_utf8_lossy(&markup).into_owned()
    } else {
        decode_with_codepage(&markup, header.encoding)
    };
    let first_image = header.first_image;
    let resolve = |src: &str| {
        let n: usize = src.strip_prefix(markup::RECORD_SCHEME)?.parse().ok()?;
        let index = first_image?.checked_add(n.checked_sub(1)?)?;
        let record = palm.record(index)?;
        Some((String::new(), record.to_vec()))
    };
    read_html_with(&markup, &resolve, &mut doc, cancel)?;
    markup::fold_anchors(&mut doc.blocks);
    check_limits(&doc, caps.blocks, caps.cells, caps.media)?;
    Ok(doc)
}
