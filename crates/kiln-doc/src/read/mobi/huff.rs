//! HUFF/CDIC decompression, which some MOBI books use instead of PalmDOC.
//!
//! The HUFF record holds two tables for the bit codes, and the CDIC records
//! that follow it hold the dictionary of phrases that the codes name. A
//! phrase may itself be coded, so a phrase can name phrases. Every index
//! into a table or the dictionary, and every offset into a record, is
//! checked, and phrases may nest only so deep.

use crate::error::{Error, Result};

fn damaged(what: &str) -> Error {
    Error::Damaged(format!("the text compression tables are damaged: {what}"))
}

/// Deepest nesting of phrases inside phrases that is followed.
const MAX_NESTING: usize = 24;
/// Most dictionary entries, across all CDIC records.
const MAX_ENTRIES: usize = 1 << 18;

#[derive(Clone, Copy)]
struct Entry {
    /// Which CDIC record holds the phrase.
    record: u32,
    start: u32,
    len: u16,
    /// A phrase that is plain text, not coded.
    literal: bool,
}

pub(super) struct Huff<'a> {
    /// Per first byte of a code: its length, whether the length is final,
    /// and the largest code of that length, left aligned in 32 bits.
    first: [(u32, bool, u64); 256],
    /// By code length: the smallest and the largest code, left aligned.
    min: [u64; 33],
    max: [u64; 33],
    cdics: Vec<&'a [u8]>,
    dictionary: Vec<Entry>,
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(bytes.try_into().ok()?))
}

impl<'a> Huff<'a> {
    /// Reads the HUFF record and the CDIC records after it.
    pub(super) fn load(huff: &[u8], cdics: &[&'a [u8]]) -> Result<Huff<'a>> {
        if huff.get(..8) != Some(b"HUFF\0\0\0\x18") {
            return Err(damaged("the first record is not HUFF"));
        }
        let off1 = be32(huff, 8).ok_or_else(|| damaged("short header"))? as usize;
        let off2 = be32(huff, 12).ok_or_else(|| damaged("short header"))? as usize;
        let mut first = [(0u32, false, 0u64); 256];
        for (i, slot) in first.iter_mut().enumerate() {
            let v = be32(huff, off1.saturating_add(i * 4)).ok_or_else(|| damaged("code table"))?;
            let len = v & 0x1F;
            let term = v & 0x80 != 0;
            if len == 0 || (len <= 8 && !term) {
                return Err(damaged("code table entry"));
            }
            let top = (u64::from(v >> 8) + 1) << (32 - len);
            *slot = (len, term, top - 1);
        }
        let mut min = [0u64; 33];
        let mut max = [(1u64 << 32) - 1; 33];
        for len in 1..=32usize {
            let lo = be32(huff, off2.saturating_add((len - 1) * 8))
                .ok_or_else(|| damaged("base table"))?;
            let hi = be32(huff, off2.saturating_add((len - 1) * 8 + 4))
                .ok_or_else(|| damaged("base table"))?;
            min[len] = u64::from(lo) << (32 - len);
            max[len] = ((u64::from(hi) + 1) << (32 - len)) - 1;
        }

        let mut dictionary: Vec<Entry> = Vec::new();
        for (index, cdic) in cdics.iter().enumerate() {
            if cdic.get(..8) != Some(b"CDIC\0\0\0\x10") {
                return Err(damaged("a dictionary record is not CDIC"));
            }
            let phrases = be32(cdic, 8).ok_or_else(|| damaged("dictionary header"))? as usize;
            let bits = be32(cdic, 12).ok_or_else(|| damaged("dictionary header"))?;
            if bits > 16 {
                return Err(damaged("dictionary entry bits"));
            }
            let n = (1usize << bits).min(phrases.saturating_sub(dictionary.len()));
            if dictionary.len() + n > MAX_ENTRIES {
                return Err(damaged("too many dictionary entries"));
            }
            for i in 0..n {
                let off = be16(cdic, 16 + i * 2).ok_or_else(|| damaged("dictionary offsets"))?;
                let at = 16 + usize::from(off);
                let blen = be16(cdic, at).ok_or_else(|| damaged("dictionary entry"))?;
                let len = blen & 0x7FFF;
                let start = at + 2;
                if start + usize::from(len) > cdic.len() {
                    return Err(damaged("dictionary entry past its record"));
                }
                dictionary.push(Entry {
                    record: index as u32,
                    start: start as u32,
                    len,
                    literal: blen & 0x8000 != 0,
                });
            }
        }
        Ok(Huff {
            first,
            min,
            max,
            cdics: cdics.to_vec(),
            dictionary,
        })
    }

    /// Decompresses one text record. The output may not pass `max` bytes.
    pub(super) fn unpack(&self, data: &[u8], max: usize) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        // Every code gives at least one byte in a sound book, so a book that
        // needs more steps than this is not one.
        let mut steps = max.saturating_mul(2).saturating_add(4096);
        self.unpack_into(data, &mut out, max, &mut steps, 0)?;
        Ok(out)
    }

    fn unpack_into(
        &self,
        data: &[u8],
        out: &mut Vec<u8>,
        max: usize,
        steps: &mut usize,
        depth: usize,
    ) -> Result<()> {
        if depth > MAX_NESTING {
            return Err(damaged("phrases nest too deeply"));
        }
        let window = |pos: usize| -> u64 {
            let mut w = [0u8; 8];
            for (i, b) in w.iter_mut().enumerate() {
                *b = data.get(pos + i).copied().unwrap_or(0);
            }
            u64::from_be_bytes(w)
        };
        let mut bits_left = (data.len() * 8) as i64;
        let mut pos = 0usize;
        let mut x = window(0);
        let mut n: i64 = 32;
        loop {
            if n <= 0 {
                pos += 4;
                x = window(pos);
                n += 32;
            }
            let code = (x >> n) & 0xFFFF_FFFF;
            let (mut len, term, mut max_code) = self.first[(code >> 24) as usize];
            if !term {
                while code < self.min[len as usize] {
                    len += 1;
                    if len > 32 {
                        return Err(damaged("a code is longer than 32 bits"));
                    }
                }
                max_code = self.max[len as usize];
            }
            n -= i64::from(len);
            bits_left -= i64::from(len);
            if bits_left < 0 {
                return Ok(());
            }
            let index = max_code
                .checked_sub(code)
                .ok_or_else(|| damaged("a code is out of range"))?
                >> (32 - len);
            let entry = usize::try_from(index)
                .ok()
                .and_then(|i| self.dictionary.get(i))
                .ok_or_else(|| damaged("a code names a phrase that does not exist"))?;
            *steps = steps
                .checked_sub(1)
                .ok_or_else(|| damaged("a record needs too many steps"))?;
            let cdic = self.cdics[entry.record as usize];
            let phrase = &cdic[entry.start as usize..entry.start as usize + usize::from(entry.len)];
            if entry.literal {
                out.extend_from_slice(phrase);
            } else {
                self.unpack_into(phrase, out, max, steps, depth + 1)?;
            }
            if out.len() > max {
                return Err(Error::TooLarge("a text record is too large"));
            }
        }
    }
}
