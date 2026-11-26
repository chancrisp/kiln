//! What each control word and control symbol does.

use super::defs::{Dest, Level, ListDef, Pn};
use super::Rtf;
use crate::error::Result;
use crate::limits::MAX_DEPTH;
use crate::model::{Align, Inline, NumStyle, Style};

/// Destinations after `\*` that Kiln reads.
fn star_known(name: &str) -> bool {
    matches!(
        name,
        "ud" | "fldinst"
            | "bkmkstart"
            | "shppict"
            | "shpinst"
            | "picprop"
            | "listtable"
            | "listoverridetable"
            | "pn"
    )
}

/// Destinations whose content is never read.
fn is_skipped(name: &str) -> bool {
    matches!(
        name,
        "colortbl"
            | "themedata"
            | "colorschememapping"
            | "datastore"
            | "latentstyles"
            | "rsidtbl"
            | "generator"
            | "xmlnstbl"
            | "mmathpr"
            | "header"
            | "headerl"
            | "headerr"
            | "headerf"
            | "footer"
            | "footerl"
            | "footerr"
            | "footerf"
            | "object"
            | "objdata"
            | "listtext"
            | "pntext"
            | "pntxta"
            | "pntxtb"
            | "private"
            | "xe"
            | "tc"
            | "tcn"
            | "txe"
            | "rxe"
            | "bkmkend"
            | "datafield"
            | "nonshppict"
            | "shprslt"
            | "falt"
            | "userprops"
            | "revtbl"
            | "pgptbl"
            | "background"
            | "pn"
            | "result"
    )
}

/// A character that a control word stands for.
fn char_word(name: &str) -> Option<&'static str> {
    Some(match name {
        "emdash" => "\u{2014}",
        "endash" => "\u{2013}",
        "emspace" => "\u{2003}",
        "enspace" => "\u{2002}",
        "qmspace" => "\u{2005}",
        "bullet" => "\u{2022}",
        "lquote" => "\u{2018}",
        "rquote" => "\u{2019}",
        "ldblquote" => "\u{201c}",
        "rdblquote" => "\u{201d}",
        "tab" => "\t",
        _ => return None,
    })
}

impl Rtf<'_> {
    /// Makes the group's destination `dest`, and the group the owner of it.
    fn set_dest(&mut self, dest: Dest) {
        let g = self.gs_mut();
        g.dest = dest;
        g.owner = true;
    }

    pub(super) fn symbol(&mut self, c: u8) -> Result<()> {
        self.flush_pending();
        if c == b'*' {
            self.star = true;
            return Ok(());
        }
        self.star = false;
        if self.gs().dest == Dest::Skip {
            return Ok(());
        }
        let literal = match c {
            b'\\' => Some("\\"),
            b'{' => Some("{"),
            b'}' => Some("}"),
            b'~' => Some("\u{a0}"),
            b'_' => Some("\u{2011}"),
            _ => None,
        };
        if let Some(s) = literal {
            if self.skip > 0 {
                self.skip -= 1;
            } else {
                self.emit_str(s);
            }
            return Ok(());
        }
        self.skip = 0;
        if c == b'\n' && self.gs().dest.is_body() {
            self.end_paragraph(false)?;
        }
        Ok(())
    }

    pub(super) fn word(&mut self, name: &str, p: Option<i32>) -> Result<()> {
        self.flush_pending();
        self.skip = 0;
        let star = std::mem::take(&mut self.star);
        let dest = self.gs().dest;
        if dest == Dest::Skip {
            return Ok(());
        }
        if star && !star_known(name) && !matches!(dest, Dest::StyleSheet | Dest::StyleEntry) {
            self.set_dest(Dest::Skip);
            return Ok(());
        }
        if self.destination(name, dest) {
            return Ok(());
        }
        match name {
            "u" => {
                if let Some(n) = p {
                    self.unicode(n);
                }
                return Ok(());
            }
            "uc" => {
                self.gs_mut().uc = p.unwrap_or(1).clamp(0, 16) as u32;
                return Ok(());
            }
            _ => {}
        }
        match dest {
            Dest::FontTable | Dest::FontEntry => self.font_word(name, p),
            Dest::StyleSheet | Dest::StyleEntry => self.style_word(name, p),
            Dest::ListTable | Dest::List | Dest::ListLevel => self.list_word(name, p),
            Dest::OverrideTable | Dest::Override => match name {
                "listid" => self.cur_override.1 = p.unwrap_or(0),
                "ls" => self.cur_override.0 = p.unwrap_or(0),
                _ => {}
            },
            Dest::Created => match name {
                "yr" => self.date[0] = p.unwrap_or(0),
                "mo" => self.date[1] = p.unwrap_or(0),
                "dy" => self.date[2] = p.unwrap_or(0),
                _ => {}
            },
            Dest::Pict => self.pict_word(name, p),
            Dest::Pn => self.pn_word(name, p),
            Dest::Body | Dest::FieldRslt => return self.body_word(name, p),
            _ => {}
        }
        Ok(())
    }

    /// Words that start a destination. Returns whether `name` was one.
    fn destination(&mut self, name: &str, dest: Dest) -> bool {
        let body = dest.is_body();
        let new = match name {
            "fonttbl" => Dest::FontTable,
            "stylesheet" => Dest::StyleSheet,
            "listtable" => Dest::ListTable,
            "listoverridetable" => Dest::OverrideTable,
            "info" => Dest::Info,
            "pict" if body => {
                self.pict.reset();
                Dest::Pict
            }
            "pict" | "bkmkstart" | "fldinst" | "fldrslt" | "footnote" if !body => Dest::Skip,
            "field" if body => {
                self.fields.push(Default::default());
                self.gs_mut().field = true;
                return true;
            }
            "fldinst" => Dest::FieldInst,
            "fldrslt" => {
                self.start_result();
                Dest::FieldRslt
            }
            "footnote" => {
                self.open_note();
                return true;
            }
            "bkmkstart" => {
                self.buf.clear();
                Dest::Bookmark
            }
            "title" if dest == Dest::Info => {
                self.buf.clear();
                Dest::Title
            }
            "author" if dest == Dest::Info => {
                self.buf.clear();
                Dest::Author
            }
            "creatim" if dest == Dest::Info => {
                self.date = [0; 3];
                Dest::Created
            }
            "list" if dest == Dest::ListTable => {
                self.cur_list = (0, ListDef::default());
                Dest::List
            }
            "listlevel" if dest == Dest::List => {
                self.cur_list.1.levels.push(Level::default());
                Dest::ListLevel
            }
            "leveltext" | "levelnumbers" | "listname" | "liststylename"
                if matches!(dest, Dest::List | Dest::ListLevel) =>
            {
                Dest::Skip
            }
            "listoverride" if dest == Dest::OverrideTable => {
                self.cur_override = (0, 0);
                Dest::Override
            }
            "pn" if body => {
                self.pn = Some(Pn::default());
                Dest::Pn
            }
            "pntext" if body => {
                self.buf.clear();
                Dest::PnText
            }
            "picprop" if dest == Dest::Pict => Dest::PictProp,
            "sp" if dest == Dest::PictProp => return true,
            "sn" if dest == Dest::PictProp => {
                self.buf.clear();
                Dest::SpName
            }
            "sv" if dest == Dest::PictProp => {
                self.buf.clear();
                Dest::SpValue
            }
            "sp" => Dest::Skip,
            // The unicode copy of an ANSI text, read once.
            "ud" if dest != Dest::Info => Dest::Skip,
            "ud" | "upr" | "shppict" | "shpinst" | "shptxt" | "shp" => return true,
            n if is_skipped(n) => Dest::Skip,
            _ => return false,
        };
        self.set_dest(new);
        true
    }

    /// The words of a `\pn` group.
    fn pn_word(&mut self, name: &str, p: Option<i32>) {
        let Some(pn) = self.pn.as_mut() else {
            return;
        };
        match name {
            "pnlvlblt" => pn.bullet = true,
            "pnlvlbody" | "pndec" => {
                pn.bullet = false;
                pn.style = NumStyle::Decimal;
            }
            "pnucrm" => pn.style = NumStyle::UpperRoman,
            "pnlcrm" => pn.style = NumStyle::LowerRoman,
            "pnucltr" => pn.style = NumStyle::UpperAlpha,
            "pnlcltr" => pn.style = NumStyle::LowerAlpha,
            "pnstart" => pn.start = p.unwrap_or(1).max(0) as u32,
            _ => {
                if let Some(n) = name
                    .strip_prefix("pnlvl")
                    .and_then(|n| n.parse::<i32>().ok())
                {
                    pn.level = (n - 1).clamp(0, 8) as u8;
                }
            }
        }
    }

    fn font_word(&mut self, name: &str, p: Option<i32>) {
        match name {
            "f" => {
                if let Some(id) = p {
                    self.cur_font = Some(id);
                    self.buf.clear();
                    self.fonts.entry(id).or_default();
                }
            }
            "fcharset" => {
                if let Some(id) = self.cur_font {
                    self.fonts.entry(id).or_default().charset = p;
                }
            }
            "cpg" => {
                if let Some(id) = self.cur_font {
                    self.fonts.entry(id).or_default().cpg = p.and_then(|c| u32::try_from(c).ok());
                }
            }
            _ => {}
        }
    }

    fn style_word(&mut self, name: &str, p: Option<i32>) {
        match name {
            "s" | "cs" => {
                if let Some(id) = p {
                    self.cur_style = Some(id);
                    self.buf.clear();
                    self.styles.entry(id).or_default();
                }
            }
            "ds" | "ts" => self.cur_style = None,
            _ => {
                let Some(def) = self.cur_style.and_then(|id| self.styles.get_mut(&id)) else {
                    return;
                };
                match name {
                    "sbasedon" => def.based_on = p.filter(|b| *b >= 0),
                    "outlinelevel" => def.outline = p.map(|v| v.clamp(0, 9) as u8),
                    _ => {}
                }
            }
        }
    }

    fn list_word(&mut self, name: &str, p: Option<i32>) {
        match name {
            "listid" => self.cur_list.0 = p.unwrap_or(0),
            "levelnfc" | "levelnfcn" => {
                if let Some(level) = self.cur_list.1.levels.last_mut() {
                    level.nfc = p.unwrap_or(0);
                }
            }
            "levelstartat" => {
                if let Some(level) = self.cur_list.1.levels.last_mut() {
                    level.start = p.unwrap_or(1);
                }
            }
            _ => {}
        }
    }

    /// A control word in the text of the document.
    fn body_word(&mut self, name: &str, p: Option<i32>) -> Result<()> {
        let on = p != Some(0);
        if let Some(s) = char_word(name) {
            self.emit_str(s);
            return Ok(());
        }
        match name {
            "par" => return self.end_paragraph(false),
            "sect" => return self.end_open(false),
            "line" => {
                self.flush_run();
                if !self.gs().hidden {
                    self.after_page = false;
                    if let Some(ctx) = self.ctxs.last_mut() {
                        ctx.inlines.push(Inline::Break);
                    }
                }
            }
            "page" => return self.page_break(),
            "chftn" => self.after_chftn = true,
            "cell" => return self.end_cell(),
            "row" => return self.end_row(),
            "nestcell" => return self.end_open(false),
            "trowd" | "trhdr" | "trleft" | "cellx" | "clmgf" | "clmrg" | "clvmgf" | "clvmrg" => {
                return self.row_word(name, p);
            }
            // Character formatting.
            "plain" => {
                let deff = self.deff;
                let g = self.gs_mut();
                g.style = Style::empty();
                g.font = deff;
                g.mono = false;
                g.hidden = false;
            }
            "b" => self.set_style(Style::BOLD, on),
            "i" => self.set_style(Style::ITALIC, on),
            "ulnone" => self.set_style(Style::UNDERLINE, false),
            "strike" | "striked" => self.set_style(Style::STRIKE, on),
            "scaps" => self.set_style(Style::SMALLCAPS, on),
            "super" => self.set_style(Style::SUP, on),
            "sub" => self.set_style(Style::SUB, on),
            "nosupersub" => {
                self.set_style(Style::SUP, false);
                self.set_style(Style::SUB, false);
            }
            "up" => self.set_style(Style::SUP, on),
            "dn" => self.set_style(Style::SUB, on),
            "ulc" => {}
            n if n.starts_with("ul") => self.set_style(Style::UNDERLINE, on),
            "v" => self.gs_mut().hidden = on,
            "f" => {
                if let Some(id) = p {
                    self.gs_mut().font = id;
                }
            }
            "cs" => {
                let mono = p
                    .and_then(|id| self.styles.get(&id))
                    .is_some_and(|s| s.mono);
                self.gs_mut().mono = mono;
            }
            // Paragraph formatting.
            "pard" => {
                self.gs_mut().pard();
                self.pn = None;
            }
            "s" => self.gs_mut().pstyle = p.unwrap_or(-1),
            "qc" => self.gs_mut().align = Align::Center,
            "qr" => self.gs_mut().align = Align::Right,
            "qj" => self.gs_mut().align = Align::Justify,
            "ql" => self.gs_mut().align = Align::Left,
            "outlinelevel" => self.gs_mut().outline = p.map(|v| v.clamp(0, 9) as u8),
            "ls" => self.gs_mut().ls = p.unwrap_or(0),
            "ilvl" => self.gs_mut().ilvl = p.unwrap_or(0).clamp(0, 8) as u8,
            "intbl" => self.gs_mut().intbl = true,
            "pagebb" => self.gs_mut().page_before = on,
            "brdrb" => self.gs_mut().rule = true,
            // The header of the document.
            "mac" => self.ansicpg = 10000,
            "ansicpg" => {
                if let Some(cp) = p.and_then(|c| u32::try_from(c).ok()) {
                    self.ansicpg = cp;
                }
            }
            "deff" => {
                if let Some(id) = p {
                    self.deff = id;
                    self.gs_mut().font = id;
                }
            }
            "paperw" | "pgwsxn" => self.page[0] = p,
            "paperh" | "pghsxn" => self.page[1] = p,
            "margt" | "margtsxn" => self.page[2] = p,
            "margr" | "margrsxn" => self.page[3] = p,
            "margb" | "margbsxn" => self.page[4] = p,
            "margl" | "marglsxn" => self.page[5] = p,
            _ => {}
        }
        Ok(())
    }

    fn set_style(&mut self, bit: Style, on: bool) {
        let g = self.gs_mut();
        if on {
            g.style.insert(bit);
        } else {
            g.style.remove(bit);
        }
    }

    /// Starts a note: its paragraphs go to a context of their own, which the
    /// end of the group closes. Past the depth cap the text stays inline.
    fn open_note(&mut self) {
        self.flush_run();
        if self.ctxs.len() >= MAX_DEPTH {
            return;
        }
        self.ctxs.push(Default::default());
        self.gs_mut().ctx_pushed = true;
    }

    /// Ends the note that the group opened.
    pub(super) fn close_note(&mut self) -> Result<()> {
        self.flush_run();
        self.end_open(false)?;
        self.close_table()?;
        self.after_chftn = false;
        let Some(ctx) = self.ctxs.pop() else {
            return Ok(());
        };
        let blocks = ctx.flow.finish();
        if !blocks.is_empty() {
            if let Some(parent) = self.ctxs.last_mut() {
                parent.inlines.push(Inline::Note(blocks));
            }
        }
        Ok(())
    }
}
