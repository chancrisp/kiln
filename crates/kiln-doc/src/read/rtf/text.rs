//! Turning the bytes and escapes of the text into characters.

use super::defs::{Dest, FontDef, Gs};
use super::Rtf;
use crate::model::{Inline, Style};
use crate::text::decode_with_codepage;

fn is_double_byte(cp: u32) -> bool {
    matches!(cp, 932 | 936 | 949 | 950)
}

impl Dest {
    /// Whether the text of a group with this destination is kept.
    fn wants_text(self) -> bool {
        matches!(
            self,
            Dest::Body
                | Dest::FieldRslt
                | Dest::Title
                | Dest::Author
                | Dest::SpName
                | Dest::SpValue
                | Dest::Bookmark
                | Dest::PnText
                | Dest::FieldInst
                | Dest::FontTable
                | Dest::FontEntry
                | Dest::StyleSheet
                | Dest::StyleEntry
        )
    }
}

impl Rtf<'_> {
    /// The code page of the bytes that `\'hh` and raw high bytes give.
    fn code_page(&self) -> u32 {
        self.fonts
            .get(&self.gs().font)
            .and_then(FontDef::code_page)
            .unwrap_or(self.ansicpg)
    }

    /// A run of plain bytes.
    pub(super) fn text(&mut self, bytes: &[u8]) {
        self.star = false;
        let mut bytes = bytes;
        if self.skip > 0 {
            let n = (self.skip as usize).min(bytes.len());
            bytes = &bytes[n..];
            self.skip -= n as u32;
        }
        let dest = self.gs().dest;
        if bytes.is_empty() {
            return;
        }
        if dest == Dest::Pict {
            self.pict.hex(bytes);
            return;
        }
        if !dest.wants_text() {
            return;
        }
        let cp = self.code_page();
        let mut start = 0;
        for (i, &b) in bytes.iter().enumerate() {
            let trail = is_double_byte(cp) && self.pending.len() % 2 == 1;
            if b < 0x80 && !trail {
                continue;
            }
            if start < i {
                self.ascii(&bytes[start..i]);
            }
            start = i + 1;
            self.push_byte(b, cp);
        }
        if start < bytes.len() {
            self.ascii(&bytes[start..]);
        }
    }

    /// `\'hh`.
    pub(super) fn hex(&mut self, b: u8) {
        self.star = false;
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        if self.gs().dest.wants_text() {
            let cp = self.code_page();
            self.push_byte(b, cp);
        }
    }

    /// The bytes of a `\binN` block.
    pub(super) fn bin(&mut self, bytes: &[u8]) {
        self.star = false;
        if self.gs().dest == Dest::Pict {
            self.pict.raw(bytes);
        }
    }

    fn push_byte(&mut self, b: u8, cp: u32) {
        if !self.pending.is_empty() && self.pending_cp != cp {
            self.flush_pending();
        }
        self.pending_cp = cp;
        self.pending.push(b);
    }

    fn ascii(&mut self, run: &[u8]) {
        self.flush_pending();
        if let Ok(s) = std::str::from_utf8(run) {
            self.emit_str(s);
        }
    }

    /// Decodes the bytes that wait for their code page.
    pub(super) fn flush_pending(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let bytes = std::mem::take(&mut self.pending);
        let s = decode_with_codepage(&bytes, self.pending_cp);
        self.emit_str(&s);
    }

    /// `\uN`: one UTF-16 unit, followed by `\uc` characters to skip.
    pub(super) fn unicode(&mut self, n: i32) {
        self.flush_pending();
        let unit = (n & 0xFFFF) as u16;
        match unit {
            0xD800..=0xDBFF => self.hi = Some(unit),
            0xDC00..=0xDFFF => match self.hi.take() {
                Some(hi) => {
                    let c = char::decode_utf16([hi, unit])
                        .next()
                        .and_then(|r| r.ok())
                        .unwrap_or('\u{fffd}');
                    self.emit_char(c);
                }
                None => self.emit_char('\u{fffd}'),
            },
            _ => {
                self.hi = None;
                self.emit_char(char::from_u32(u32::from(unit)).unwrap_or('\u{fffd}'));
            }
        }
        self.skip = self.gs().uc;
    }

    pub(super) fn emit_char(&mut self, c: char) {
        let mut b = [0u8; 4];
        self.emit_str(c.encode_utf8(&mut b));
    }

    /// The style that text has in the group.
    fn style_of(&self, g: &Gs) -> Style {
        let mut style = g.style;
        if g.mono || self.fonts.get(&g.font).is_some_and(FontDef::is_mono) {
            style |= Style::CODE;
        }
        if g.in_link {
            style.remove(Style::UNDERLINE);
        }
        style
    }

    /// Sends decoded text where the group's destination wants it.
    pub(super) fn emit_str(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let g = *self.gs();
        match g.dest {
            Dest::Body | Dest::FieldRslt => {
                if g.hidden {
                    return;
                }
                let mut s = s;
                if std::mem::take(&mut self.after_chftn) {
                    s = s.strip_prefix(' ').unwrap_or(s);
                    if s.is_empty() {
                        return;
                    }
                }
                let style = self.style_of(&g);
                if style != self.run_style && !self.run.is_empty() {
                    self.flush_run();
                }
                self.run_style = style;
                self.run.push_str(s);
                self.after_page = false;
            }
            Dest::Title
            | Dest::Author
            | Dest::SpName
            | Dest::SpValue
            | Dest::Bookmark
            | Dest::PnText => {
                self.buf.push_str(s);
            }
            Dest::FieldInst => {
                if let Some(field) = self.fields.last_mut() {
                    field.inst.push_str(s);
                }
            }
            Dest::FontTable | Dest::FontEntry | Dest::StyleSheet | Dest::StyleEntry => {
                for c in s.chars() {
                    if c == ';' {
                        self.commit_name(g.dest);
                    } else {
                        self.buf.push(c);
                    }
                }
            }
            _ => {}
        }
    }

    /// A font or style name ends at a semicolon.
    fn commit_name(&mut self, dest: Dest) {
        let name = std::mem::take(&mut self.buf);
        match dest {
            Dest::FontTable | Dest::FontEntry => {
                if let Some(id) = self.cur_font {
                    self.fonts.entry(id).or_default().name = name.trim().to_string();
                }
            }
            _ => {
                if let Some(id) = self.cur_style {
                    self.styles.entry(id).or_default().set_name(&name);
                }
            }
        }
    }

    /// Moves the text read so far into the paragraph.
    pub(super) fn flush_run(&mut self) {
        self.flush_pending();
        if self.run.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.run);
        let style = self.run_style;
        if let Some(ctx) = self.ctxs.last_mut() {
            ctx.inlines.push(Inline::Text { text, style });
        }
    }
}
