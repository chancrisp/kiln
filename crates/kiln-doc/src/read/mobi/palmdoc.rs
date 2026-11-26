//! PalmDOC LZ77 decompression.

use crate::error::{Error, Result};

fn damaged() -> Error {
    Error::Damaged("a text record does not decompress".into())
}

/// Decompresses one record. The output may not pass `max` bytes.
///
/// Each byte of the input is one of:
/// - `0x00` or `0x09..=0x7F`: itself;
/// - `0x01..=0x08`: that many literal bytes follow;
/// - `0x80..=0xBF`: with the next byte, a copy of three to ten bytes from up
///   to 2047 bytes back (`11` bits of distance, `3` bits of length less 3);
/// - `0xC0..=0xFF`: a space and the byte with its high bit cleared.
pub(super) fn decompress(input: &[u8], max: usize) -> Result<Vec<u8>> {
    let mut out: Vec<u8> = Vec::with_capacity(input.len().saturating_mul(2).min(max));
    let mut i = 0;
    while i < input.len() {
        let c = input[i];
        i += 1;
        match c {
            0x00 | 0x09..=0x7F => out.push(c),
            0x01..=0x08 => {
                let n = usize::from(c);
                let run = input.get(i..i + n).ok_or_else(damaged)?;
                out.extend_from_slice(run);
                i += n;
            }
            0x80..=0xBF => {
                let low = *input.get(i).ok_or_else(damaged)?;
                i += 1;
                let pair = (u16::from(c) << 8) | u16::from(low);
                let distance = usize::from((pair >> 3) & 0x7FF);
                let length = usize::from(pair & 7) + 3;
                if distance == 0 || distance > out.len() {
                    return Err(damaged());
                }
                if out.len() + length > max {
                    return Err(Error::TooLarge("a text record is too large"));
                }
                // The copy may overlap what it writes, so it goes a byte at
                // a time.
                for _ in 0..length {
                    out.push(out[out.len() - distance]);
                }
            }
            0xC0..=0xFF => {
                out.push(b' ');
                out.push(c ^ 0x80);
            }
        }
        if out.len() > max {
            return Err(Error::TooLarge("a text record is too large"));
        }
    }
    Ok(out)
}
