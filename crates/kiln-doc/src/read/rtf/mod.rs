//! RTF, read by a byte-level tokenizer and an explicit group stack.
//!
//! The reader keeps what the model holds: headings, paragraphs, lists,
//! tables, quotes, code, pictures, links, notes and page setup. Group depth
//! past [`MAX_RTF_DEPTH`] is refused as damaged. A field's instruction is read
//! only to find a hyperlink target: nothing is fetched, included or run, and
//! `\object` and `\objdata` are skipped. Pictures come only from `\pict` data
//! inside the file.

mod defs;
mod fields;
mod lexer;
mod para;
mod pict;
mod table;
#[cfg(test)]
mod tests;
mod text;
mod words;

use std::collections::HashMap;

use super::docx::Caps;
use crate::error::{Error, Result};
use crate::limits::{MAX_BLOCKS, MAX_RTF_DEPTH, MAX_TABLE_CELLS};
use crate::model::{Document, Inline, Media, Meta, PageSetup, Style};
use defs::{Dest, FontDef, Gs, ListDef, Pn, StyleDef};
use fields::Field;
use lexer::{Lexer, Tok};
use pict::PictAcc;
use table::Ctx;

/// Reads an RTF file. `cancel` is polled while the file is read.
pub fn read_rtf(bytes: &[u8], cancel: &dyn Fn() -> bool) -> Result<Document> {
    let caps = Caps {
        blocks: MAX_BLOCKS,
        cells: MAX_TABLE_CELLS,
        text: u64::MAX,
    };
    read_rtf_with(bytes, cancel, caps)
}

/// Reads an RTF file with the given caps, which tests make small.
pub(crate) fn read_rtf_with(
    bytes: &[u8],
    cancel: &dyn Fn() -> bool,
    caps: Caps,
) -> Result<Document> {
    let mut rtf = Rtf::new(cancel, caps);
    rtf.run(bytes)?;
    rtf.finish()
}

/// The reader's state.
struct Rtf<'c> {
    cancel: &'c dyn Fn() -> bool,
    caps: Caps,
    counters: super::flow::ListCounters,
    ticks: usize,
    blocks: usize,
    cells: usize,
    /// The formatting of each open group.
    groups: Vec<Gs>,
    /// What `gs` gives when no group is open.
    fallback: Gs,
    /// A `\*` was just read.
    star: bool,
    /// How many fallback characters after a `\u` are still to be skipped.
    skip: u32,
    /// A `\chftn` was just read: the space after it is not text.
    after_chftn: bool,
    /// A `\page` was just read: the `\par` after it is not a paragraph.
    after_page: bool,
    ansicpg: u32,
    deff: i32,
    fonts: HashMap<i32, FontDef>,
    cur_font: Option<i32>,
    styles: HashMap<i32, StyleDef>,
    cur_style: Option<i32>,
    lists: HashMap<i32, ListDef>,
    cur_list: (i32, ListDef),
    overrides: HashMap<i32, i32>,
    /// The list override being read: its `\ls` and its `\listid`.
    cur_override: (i32, i32),
    /// The text of a title, an author, a name or a bookmark being read.
    buf: String,
    meta: Meta,
    date: [i32; 3],
    first_title: Option<String>,
    /// Width, height, then top, right, bottom and left margins in twips.
    page: [Option<i32>; 6],
    media: Media,
    /// The text that the current style has not yet been closed over.
    run: String,
    run_style: Style,
    /// Bytes in a code page that wait for the rest of their character.
    pending: Vec<u8>,
    pending_cp: u32,
    /// The first half of a surrogate pair from `\u`.
    hi: Option<u16>,
    ctxs: Vec<Ctx>,
    fields: Vec<Field>,
    pict: PictAcc,
    /// Anchors seen in a blank paragraph, for the next one.
    anchors: Vec<String>,
    /// Counts the paragraphs ended, so that a field knows if it spans one.
    serial: u64,
    /// The legacy list that the last `\pn` group gave, until `\pard`.
    pn: Option<Pn>,
    /// The legacy list that this paragraph's `\pntext` shows.
    pn_text: Option<Pn>,
}

impl<'c> Rtf<'c> {
    fn new(cancel: &'c dyn Fn() -> bool, caps: Caps) -> Self {
        Rtf {
            cancel,
            caps,
            counters: Default::default(),
            ticks: 0,
            blocks: 0,
            cells: 0,
            groups: Vec::new(),
            fallback: Gs::root(0),
            star: false,
            skip: 0,
            after_chftn: false,
            after_page: false,
            ansicpg: 1252,
            deff: 0,
            fonts: HashMap::new(),
            cur_font: None,
            styles: HashMap::new(),
            cur_style: None,
            lists: HashMap::new(),
            cur_list: (0, ListDef::default()),
            overrides: HashMap::new(),
            cur_override: (0, 0),
            buf: String::new(),
            meta: Meta::default(),
            date: [0; 3],
            first_title: None,
            page: [None; 6],
            media: Media::default(),
            run: String::new(),
            run_style: Style::empty(),
            pending: Vec::new(),
            pending_cp: 1252,
            hi: None,
            ctxs: vec![Ctx::default()],
            fields: Vec::new(),
            pict: PictAcc::default(),
            anchors: Vec::new(),
            serial: 0,
            pn: None,
            pn_text: None,
        }
    }

    fn gs(&self) -> &Gs {
        self.groups.last().unwrap_or(&self.fallback)
    }

    fn gs_mut(&mut self) -> &mut Gs {
        match self.groups.last_mut() {
            Some(g) => g,
            None => &mut self.fallback,
        }
    }

    fn count_block(&mut self) -> Result<()> {
        self.blocks += 1;
        if self.blocks > self.caps.blocks {
            return Err(Error::TooLarge("it holds too many blocks"));
        }
        Ok(())
    }

    fn count_cell(&mut self) -> Result<()> {
        self.cells += 1;
        if self.cells > self.caps.cells {
            return Err(Error::TooLarge("it holds too many table cells"));
        }
        Ok(())
    }

    /// Reads the whole file.
    fn run(&mut self, data: &[u8]) -> Result<()> {
        let head = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(data);
        let head = match head.iter().position(|b| !b.is_ascii_whitespace()) {
            Some(at) => &head[at..],
            None => &[],
        };
        if !head.starts_with(b"{\\rtf") {
            return Err(Error::Damaged("this is not an RTF file".to_string()));
        }
        if (self.cancel)() {
            return Err(Error::Cancelled);
        }
        let mut lexer = Lexer::new(head);
        while let Some(tok) = lexer.next()? {
            self.ticks += 1;
            if self.ticks % 1024 == 0 && (self.cancel)() {
                return Err(Error::Cancelled);
            }
            match tok {
                Tok::Open => self.open()?,
                Tok::Close => {
                    if self.close()? {
                        break;
                    }
                }
                Tok::Word(name, param) => self.word(name, param)?,
                Tok::Symbol(c) => self.symbol(c)?,
                Tok::Hex(b) => self.hex(b),
                Tok::Text(bytes) => self.text(bytes),
                Tok::Bin(bytes) => self.bin(bytes),
            }
        }
        Ok(())
    }

    fn open(&mut self) -> Result<()> {
        self.flush_pending();
        self.skip = 0;
        self.star = false;
        if self.groups.len() >= MAX_RTF_DEPTH {
            return Err(Error::Damaged(
                "its groups are nested too deeply".to_string(),
            ));
        }
        let parent = self.groups.last().copied().unwrap_or(Gs::root(self.deff));
        let mut g = parent;
        g.owner = false;
        g.ctx_pushed = false;
        g.field = false;
        g.dest = match parent.dest {
            Dest::FontTable => Dest::FontEntry,
            Dest::StyleSheet => {
                self.cur_style = Some(0);
                Dest::StyleEntry
            }
            d => d,
        };
        self.groups.push(g);
        Ok(())
    }

    /// Ends a group. Returns whether it was the outermost one.
    fn close(&mut self) -> Result<bool> {
        self.flush_pending();
        self.skip = 0;
        self.star = false;
        let g = *self.gs();
        if g.owner {
            self.finish_dest(g.dest);
        }
        if g.ctx_pushed {
            self.close_note()?;
        }
        if g.field {
            self.fields.pop();
        }
        let root = self.groups.len() <= 1;
        if root {
            self.end_open(false)?;
            self.close_table()?;
        }
        self.groups.pop();
        Ok(root)
    }

    /// What the end of the group that set `dest` completes.
    fn finish_dest(&mut self, dest: Dest) {
        match dest {
            Dest::Title => {
                let title = std::mem::take(&mut self.buf).trim().to_string();
                if self.meta.title.is_none() && !title.is_empty() {
                    self.meta.title = Some(title);
                }
            }
            Dest::Author => {
                let names = std::mem::take(&mut self.buf);
                for name in names.split(';').map(str::trim) {
                    if !name.is_empty() && !self.meta.authors.iter().any(|a| a == name) {
                        self.meta.authors.push(name.to_string());
                    }
                }
            }
            Dest::Created => {
                let [y, m, d] = self.date;
                if y > 0 && self.meta.date.is_none() {
                    self.meta.date = Some(if m > 0 && d > 0 {
                        format!("{y:04}-{m:02}-{d:02}")
                    } else {
                        format!("{y:04}")
                    });
                }
            }
            Dest::List => {
                let (id, list) = std::mem::take(&mut self.cur_list);
                self.lists.insert(id, list);
            }
            Dest::Override => {
                let (ls, id) = self.cur_override;
                self.overrides.insert(ls, id);
            }
            Dest::Pict => self.end_pict(),
            Dest::SpName => {
                self.pict.prop = std::mem::take(&mut self.buf).trim().to_string();
            }
            Dest::SpValue => {
                let value = std::mem::take(&mut self.buf);
                if self.pict.prop == "wzDescription" {
                    self.pict.alt = value.trim().to_string();
                }
            }
            Dest::FieldRslt => self.end_result(),
            Dest::PnText => {
                let marker = std::mem::take(&mut self.buf);
                self.pn_text = Some(Pn::from_marker(&marker));
            }
            Dest::Bookmark => {
                let name = std::mem::take(&mut self.buf).trim().to_string();
                if !name.is_empty() && name != "_GoBack" {
                    self.flush_run();
                    if let Some(ctx) = self.ctxs.last_mut() {
                        ctx.inlines.push(Inline::Anchor(name));
                    }
                }
            }
            _ => {}
        }
    }

    /// Ends the groups that the file left open and builds the document.
    fn finish(mut self) -> Result<Document> {
        while !self.groups.is_empty() {
            self.close()?;
        }
        self.flush_run();
        self.end_open(false)?;
        self.close_table()?;
        let blocks = self.ctxs.pop().map(|c| c.flow.finish()).unwrap_or_default();
        let mut meta = self.meta;
        if meta.title.is_none() {
            meta.title = self.first_title;
        }
        let twips = |i: usize, default: i32| self.page[i].unwrap_or(default) as f32 / 20.0;
        let page = match (self.page[0], self.page[1]) {
            (Some(w), Some(h)) if w > 0 && h > 0 => Some(PageSetup {
                width_pt: w as f32 / 20.0,
                height_pt: h as f32 / 20.0,
                margins_pt: [
                    twips(2, 1440),
                    twips(3, 1440),
                    twips(4, 1440),
                    twips(5, 1440),
                ],
            }),
            _ => None,
        };
        Ok(Document {
            meta,
            blocks,
            media: self.media,
            page,
            running: None,
        })
    }
}
