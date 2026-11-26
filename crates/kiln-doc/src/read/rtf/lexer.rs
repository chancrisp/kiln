//! The RTF tokenizer: a byte-level state machine with no recursion.

use crate::error::{Error, Result};

/// One piece of an RTF file.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Tok<'a> {
    /// `{`.
    Open,
    /// `}`.
    Close,
    /// A control word and its number, such as `\fs24`.
    Word(&'a str, Option<i32>),
    /// A control symbol such as `\~` or `\*`.
    Symbol(u8),
    /// `\'hh`: one byte in the current code page.
    Hex(u8),
    /// A run of plain bytes.
    Text(&'a [u8]),
    /// The raw bytes that `\binN` announced.
    Bin(&'a [u8]),
}

pub(super) struct Lexer<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Lexer<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Lexer { data, pos: 0 }
    }

    /// The next token, or `None` at the end of the file. A `\bin` length
    /// that is negative or longer than the rest of the file is `Damaged`.
    pub(super) fn next(&mut self) -> Result<Option<Tok<'a>>> {
        loop {
            let Some(&b) = self.data.get(self.pos) else {
                return Ok(None);
            };
            match b {
                b'{' => {
                    self.pos += 1;
                    return Ok(Some(Tok::Open));
                }
                b'}' => {
                    self.pos += 1;
                    return Ok(Some(Tok::Close));
                }
                b'\r' | b'\n' => self.pos += 1,
                b'\\' => {
                    if let Some(tok) = self.control()? {
                        return Ok(Some(tok));
                    }
                }
                _ => {
                    let start = self.pos;
                    while self
                        .data
                        .get(self.pos)
                        .is_some_and(|c| !matches!(c, b'{' | b'}' | b'\\' | b'\r' | b'\n'))
                    {
                        self.pos += 1;
                    }
                    return Ok(Some(Tok::Text(&self.data[start..self.pos])));
                }
            }
        }
    }

    /// Reads the control at a backslash. `None` means there was nothing to
    /// return and the caller reads on.
    fn control(&mut self) -> Result<Option<Tok<'a>>> {
        self.pos += 1;
        let Some(&c) = self.data.get(self.pos) else {
            return Ok(None);
        };
        if c.is_ascii_alphabetic() {
            let start = self.pos;
            while self.data.get(self.pos).is_some_and(u8::is_ascii_alphabetic) {
                self.pos += 1;
            }
            let name = std::str::from_utf8(&self.data[start..self.pos]).unwrap_or("");
            let param = self.number();
            if self.data.get(self.pos) == Some(&b' ') {
                self.pos += 1;
            }
            if name == "bin" {
                let len = param.unwrap_or(0);
                let rest = self.data.len() - self.pos;
                if len < 0 || len as usize > rest {
                    return Err(Error::Damaged(
                        "a binary block is longer than the file".to_string(),
                    ));
                }
                let raw = &self.data[self.pos..self.pos + len as usize];
                self.pos += len as usize;
                return Ok(Some(Tok::Bin(raw)));
            }
            return Ok(Some(Tok::Word(name, param)));
        }
        self.pos += 1;
        match c {
            b'\'' => {
                let hi = self.data.get(self.pos).and_then(|b| hex_digit(*b));
                let lo = self.data.get(self.pos + 1).and_then(|b| hex_digit(*b));
                match (hi, lo) {
                    (Some(h), Some(l)) => {
                        self.pos += 2;
                        Ok(Some(Tok::Hex(h << 4 | l)))
                    }
                    _ => Ok(None),
                }
            }
            b'\r' | b'\n' => Ok(Some(Tok::Symbol(b'\n'))),
            c => Ok(Some(Tok::Symbol(c))),
        }
    }

    /// An optional signed number after a control word.
    fn number(&mut self) -> Option<i32> {
        let mut at = self.pos;
        let negative = self.data.get(at) == Some(&b'-');
        if negative {
            at += 1;
        }
        if !self.data.get(at).is_some_and(u8::is_ascii_digit) {
            return None;
        }
        let mut n: i64 = 0;
        while let Some(d) = self.data.get(at).filter(|d| d.is_ascii_digit()) {
            n = (n * 10 + i64::from(d - b'0')).min(i64::from(i32::MAX) + 1);
            at += 1;
        }
        self.pos = at;
        let n = if negative { -n } else { n };
        Some(n.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32)
    }
}

fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(data: &[u8]) -> Vec<String> {
        let mut lx = Lexer::new(data);
        let mut out = Vec::new();
        while let Some(t) = lx.next().unwrap() {
            out.push(format!("{t:?}"));
        }
        out
    }

    #[test]
    fn words_numbers_and_delimiters() {
        assert_eq!(
            all(br"\b\fs-24 x\par y"),
            [
                r#"Word("b", None)"#,
                r#"Word("fs", Some(-24))"#,
                "Text([120])",
                r#"Word("par", None)"#,
                "Text([121])"
            ]
        );
        // Only one space after a word belongs to it.
        assert_eq!(all(b"\\b  x")[1], "Text([32, 120])");
        // A number is clamped, not overflowed.
        assert_eq!(
            all(br"\x99999999999999999999")[0],
            r#"Word("x", Some(2147483647))"#
        );
    }

    #[test]
    fn symbols_hex_and_line_ends() {
        assert_eq!(
            all(b"\\*\\'e9\\'zz\\~\n\\\nx\\"),
            [
                "Symbol(42)",
                "Hex(233)",
                "Text([122, 122])",
                "Symbol(126)",
                "Symbol(10)",
                "Text([120])"
            ]
        );
    }

    #[test]
    fn bin_is_raw() {
        assert_eq!(all(b"\\bin3 {}\\x"), ["Bin([123, 125, 92])", "Text([120])"]);
    }
}
