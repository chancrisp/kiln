//! RTF writer: ASCII text with `\ansicpg1252`, and `\uN?` for everything
//! past ASCII.
//!
//! The same model always gives the same bytes. Every list is its own entry
//! in the list tables, so numbering restarts where the model says.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Cursor;
use std::rc::Rc;

use image::ImageReader;

use super::docx::{layout, paper_for_locale, Placed};
use super::plain_blocks;
use crate::error::{Error, Result};
use crate::limits::MAX_IMAGE_REFERENCE_BYTES;
use crate::model::{
    Align, Block, BlockLook, Border, Cell, CellLook, Document, Float, FloatContent, FontKind,
    Inline, Media, MediaId, NumStyle, Ordered, PageSetup, Rgb, RunLook, Running, RunningBit, Style,
    Table,
};
use crate::read::clean_href;

/// The paragraph styles, by their `\s` number.
const STYLE_QUOTE: u8 = 7;
const STYLE_CODE: u8 = 8;
const STYLE_NOTE: u8 = 9;
const STYLE_LIST: u8 = 10;
const STYLE_CAPTION: u8 = 11;
const STYLE_CONTINUE: u8 = 12;

/// Most fonts and colours a document names beyond the ones it always has.
const MAX_FONTS: usize = 256;
const MAX_COLORS: usize = 256;
/// Most tab stops written for one paragraph.
const MAX_TABS: usize = 32;
/// Most columns a part of a page is set in.
const MAX_COLUMNS: u8 = 6;

/// Writes `doc` as an RTF file.
/// The pictures are written once for each reference to them, so their bytes
/// as written, after any conversion to PNG, may add up to the cap on picture
/// references; more is `TooLarge`.
pub fn write_rtf(doc: &Document) -> Result<Vec<u8>> {
    write_rtf_with(doc, &|| false)
}

/// As [`write_rtf`], polling `cancel` before each picture is converted. Once
/// the cap on picture references is passed, no further picture is converted.
pub fn write_rtf_with(doc: &Document, cancel: &dyn Fn() -> bool) -> Result<Vec<u8>> {
    write_rtf_capped(doc, MAX_IMAGE_REFERENCE_BYTES, cancel)
}

fn write_rtf_capped(
    doc: &Document,
    max_picture_bytes: u64,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<u8>> {
    let page = doc.page.unwrap_or_else(paper_for_locale);
    let mut w = Writer::new(&doc.media, page, max_picture_bytes, cancel);
    if let Some(r) = doc.running.as_deref() {
        w.set_running(r);
    }
    let mut body = String::new();
    w.blocks(&doc.blocks, &Ctx::default(), &mut body);
    if w.cancelled {
        return Err(Error::Cancelled);
    }
    if w.too_large {
        return Err(Error::TooLarge("its pictures are used too many times"));
    }
    // The header and footer, made before the font and colour tables so that
    // their fonts and colours are in them.
    let running = doc
        .running
        .as_deref()
        .map(|r| w.running_groups(r))
        .unwrap_or_default();

    let mut out = String::new();
    out.push_str("{\\rtf1\\ansi\\ansicpg1252\\uc1\\deff0\n");
    out.push_str(
        "{\\fonttbl{\\f0\\froman\\fcharset0 Times New Roman;}{\\f1\\fmodern\\fcharset0 Consolas;}",
    );
    for (i, (name, kind)) in w.fonts.iter().enumerate() {
        let family = match kind {
            FontKind::Serif => "\\froman",
            FontKind::Sans => "\\fswiss",
            FontKind::Mono => "\\fmodern",
            FontKind::Unknown => "\\fnil",
        };
        let _ = write!(out, "{{\\f{}{family}\\fcharset0 ", i + 2);
        escape(&name.replace(';', ","), &mut out);
        out.push_str(";}");
    }
    out.push_str("}\n");
    out.push_str("{\\colortbl;\\red5\\green99\\blue193;");
    for [r, g, b] in &w.colors {
        let _ = write!(out, "\\red{r}\\green{g}\\blue{b};");
    }
    out.push_str("}\n");
    out.push_str(&stylesheet());
    out.push_str(&w.list_tables());
    out.push_str(&info(doc));
    let twips = |pt: f32| (f64::from(pt) * 20.0).round() as i64;
    let _ = writeln!(
        out,
        "\\paperw{}\\paperh{}\\margl{}\\margr{}\\margt{}\\margb{}",
        twips(page.width_pt),
        twips(page.height_pt),
        twips(page.margins_pt[3]),
        twips(page.margins_pt[1]),
        twips(page.margins_pt[0]),
        twips(page.margins_pt[2]),
    );
    out.push_str(&running);
    out.push_str(&body);
    out.push_str("}\n");
    Ok(out.into_bytes())
}

fn stylesheet() -> String {
    let mut s = String::from("{\\stylesheet{\\s0\\snext0 Normal;}");
    for (n, size) in [(1, 36), (2, 32), (3, 28), (4, 26), (5, 24), (6, 22)] {
        let _ = write!(
            s,
            "{{\\s{n}\\sbasedon0\\snext0\\outlinelevel{}\\keepn\\b\\fs{size} heading {n};}}",
            n - 1
        );
    }
    let _ = writeln!(
        s,
        "{{\\s{STYLE_QUOTE}\\sbasedon0\\snext0\\li720\\ri720\\i Quote;}}\
         {{\\s{STYLE_CODE}\\sbasedon0\\snext0\\f1\\fs20 Source Code;}}\
         {{\\s{STYLE_NOTE}\\sbasedon0\\snext{STYLE_NOTE}\\fs20 footnote text;}}\
         {{\\s{STYLE_LIST}\\sbasedon0\\snext{STYLE_LIST} List Paragraph;}}\
         {{\\s{STYLE_CAPTION}\\sbasedon0\\snext0\\i\\fs20 caption;}}\
         {{\\s{STYLE_CONTINUE}\\sbasedon0\\snext{STYLE_CONTINUE} List Continue;}}}}"
    );
    s
}

/// The title, authors and date.
fn info(doc: &Document) -> String {
    let mut s = String::new();
    let meta = &doc.meta;
    if let Some(t) = meta.title.as_deref().filter(|t| !t.is_empty()) {
        s.push_str("{\\title ");
        escape(t, &mut s);
        s.push('}');
    }
    if !meta.authors.is_empty() {
        s.push_str("{\\author ");
        escape(&meta.authors.join("; "), &mut s);
        s.push('}');
    }
    if let Some((y, m, d)) = meta.date.as_deref().and_then(parse_date) {
        let _ = write!(s, "{{\\creatim\\yr{y}\\mo{m}\\dy{d}}}");
    }
    if s.is_empty() {
        s
    } else {
        format!("{{\\info{s}}}\n")
    }
}

/// The year, month and day of a date that starts `yyyy-mm-dd`.
fn parse_date(date: &str) -> Option<(u32, u32, u32)> {
    let b = date.as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| date.get(r)?.parse::<u32>().ok();
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    ((1..=12).contains(&m) && (1..=31).contains(&d) && y > 0).then_some((y, m, d))
}

/// Writes text with the escapes of the format: braces and backslashes, tabs
/// and line breaks as words, and everything past ASCII as UTF-16 `\u`.
fn escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\t' => out.push_str("\\tab "),
            '\n' => out.push_str("\\line "),
            c if c.is_control() => {}
            c if c.is_ascii() => out.push(c),
            c => {
                let mut units = [0u16; 2];
                for u in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{}?", *u as i16);
                }
            }
        }
    }
}

/// A bookmark name that Word accepts.
fn bookmark_name(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(40)
        .collect();
    if s.is_empty() {
        s.push('_');
    }
    s
}

fn nfc(style: NumStyle) -> u8 {
    match style {
        NumStyle::Decimal => 0,
        NumStyle::UpperRoman => 1,
        NumStyle::LowerRoman => 2,
        NumStyle::UpperAlpha => 3,
        NumStyle::LowerAlpha => 4,
    }
}

/// Points as twips.
fn tw(pt: f32) -> i64 {
    let t = f64::from(pt) * 20.0;
    if t.is_finite() {
        t.round().clamp(-1e9, 1e9) as i64
    } else {
        0
    }
}

fn align_word(align: Align) -> &'static str {
    match align {
        Align::Left => "",
        Align::Center => "\\qc",
        Align::Right => "\\qr",
        Align::Justify => "\\qj",
    }
}

/// How the paragraphs being written are set.
#[derive(Clone, Copy, Default)]
struct Ctx {
    /// Paragraphs get the Quote style.
    quote: bool,
    /// Paragraphs get the footnote text style.
    note: bool,
    /// Inside a table cell.
    cell: bool,
    /// The alignment that a paragraph without its own takes from its cell.
    align: Align,
    /// The nesting level of the list that is being written.
    level: u8,
}

/// The look of the first span of some paragraphs.
fn first_look(blocks: &[Block]) -> Option<RunLook> {
    blocks.iter().find_map(|b| match b.plain() {
        Block::Paragraph { content, .. } | Block::Heading { content, .. } => {
            content.iter().find_map(|i| match i {
                Inline::Span { look, .. } => Some((**look).clone()),
                _ => None,
            })
        }
        _ => None,
    })
}

/// Whether a picture is JPEG, and the bytes to write.
type Embedded = (bool, Vec<u8>);

struct Writer<'a> {
    media: &'a Media,
    page: PageSetup,
    /// For each list: its numbering, and the bullet the source drew.
    lists: Vec<(Option<Ordered>, Option<char>)>,
    /// The fonts that spans name, from `\f2` on.
    fonts: Vec<(String, FontKind)>,
    /// The colours that looks use, from `\cf2` on.
    colors: Vec<Rgb>,
    /// Inside a span: its text sets bold and italic for itself.
    in_span: bool,
    /// The span being written has a colour of its own.
    span_color: bool,
    /// The columns of the part of the page being written, and the gap.
    cols: (u8, f32),
    /// The section words of the header and footer: for the first section,
    /// and for the others.
    running_first: String,
    running_rest: String,
    /// For each picture: whether it is JPEG, and the bytes to write; `None`
    /// when it cannot be written.
    pictures: HashMap<MediaId, Option<Rc<Embedded>>>,
    /// Picture bytes written so far, one count for every reference.
    picture_bytes: u64,
    max_picture_bytes: u64,
    /// A reference went past the cap; its picture was not written.
    too_large: bool,
    cancel: &'a dyn Fn() -> bool,
    /// The cancel check said stop; no further picture is converted.
    cancelled: bool,
    in_note: bool,
    /// The next paragraph starts with the note's reference mark.
    marker: bool,
    /// Whether a float's text is being written, inside which another float
    /// is written where it is.
    in_float: bool,
    /// Floats written so far.
    shapes: u32,
}

impl<'a> Writer<'a> {
    fn new(
        media: &'a Media,
        page: PageSetup,
        max_picture_bytes: u64,
        cancel: &'a dyn Fn() -> bool,
    ) -> Self {
        Writer {
            media,
            page,
            lists: Vec::new(),
            fonts: Vec::new(),
            colors: Vec::new(),
            in_span: false,
            span_color: false,
            cols: (1, 0.0),
            running_first: String::new(),
            running_rest: String::new(),
            pictures: HashMap::new(),
            picture_bytes: 0,
            max_picture_bytes,
            too_large: false,
            cancel,
            cancelled: false,
            in_note: false,
            marker: false,
            in_float: false,
            shapes: 0,
        }
    }

    fn text_width_twips(&self) -> i64 {
        let w = self.page.width_pt - self.page.margins_pt[1] - self.page.margins_pt[3];
        ((f64::from(w) * 20.0).round() as i64).max(720)
    }

    fn list_tables(&self) -> String {
        if self.lists.is_empty() {
            return String::new();
        }
        let mut s = String::from("{\\*\\listtable");
        for (i, (ordered, bullet)) in self.lists.iter().enumerate() {
            let id = i + 1;
            let _ = write!(s, "{{\\list\\listtemplateid{id}");
            for level in 0..9 {
                let indent = 720 * (level + 1);
                match ordered {
                    None => {
                        let code = bullet.map_or(8226i16, |c| c as u32 as u16 as i16);
                        let _ = write!(
                            s,
                            "{{\\listlevel\\levelnfc23\\leveljc0\\levelstartat1\\levelfollow0\
                             {{\\leveltext\\'01\\u{code} ?;}}{{\\levelnumbers;}}\\fi-360\\li{indent}}}"
                        );
                    }
                    Some(o) => {
                        let _ = write!(
                            s,
                            "{{\\listlevel\\levelnfc{}\\leveljc0\\levelstartat{}\\levelfollow0\
                             {{\\leveltext\\'02\\'0{level}.;}}{{\\levelnumbers\\'01;}}\\fi-360\\li{indent}}}",
                            nfc(o.style),
                            o.start
                        );
                    }
                }
            }
            let _ = write!(s, "\\listid{id}}}");
        }
        s.push_str("}\n{\\*\\listoverridetable");
        for id in 1..=self.lists.len() {
            let _ = write!(
                s,
                "{{\\listoverride\\listid{id}\\listoverridecount0\\ls{id}}}"
            );
        }
        s.push_str("}\n");
        s
    }

    // -- blocks -----------------------------------------------------------

    fn blocks(&mut self, blocks: &[Block], ctx: &Ctx, out: &mut String) {
        for block in blocks {
            self.block(block, ctx, out);
        }
    }

    /// Starts a paragraph: its style, its properties, and in a note the
    /// reference mark.
    fn para_start(
        &mut self,
        style: Option<u8>,
        extra: &str,
        align: Align,
        ctx: &Ctx,
        out: &mut String,
    ) {
        out.push_str("\\pard\\plain");
        if ctx.cell {
            out.push_str("\\intbl");
        }
        if let Some(s) = style {
            let _ = write!(out, "\\s{s}");
        }
        out.push_str(extra);
        out.push_str(align_word(align));
        out.push(' ');
        if self.marker {
            self.marker = false;
            out.push_str("{\\super\\chftn} ");
        }
    }

    /// The number of a colour in the colour table, adding it when it is new;
    /// `None` once the table is full.
    fn color_index(&mut self, c: Rgb) -> Option<usize> {
        if let Some(i) = self.colors.iter().position(|x| *x == c) {
            return Some(i + 2);
        }
        if self.colors.len() < MAX_COLORS {
            self.colors.push(c);
            return Some(self.colors.len() + 1);
        }
        None
    }

    /// The words of a border: its line, thickness and colour.
    fn border_words(&mut self, b: &Border, out: &mut String) {
        let w = tw(b.width_pt).clamp(2, 75);
        let _ = write!(out, "\\brdrs\\brdrw{w}");
        if let Some(i) = self.color_index(b.color) {
            let _ = write!(out, "\\brdrcf{i}");
        }
    }

    /// The paragraph words that a block's look asks for.
    fn look_words(&mut self, look: Option<&BlockLook>) -> String {
        let Some(l) = look else {
            return String::new();
        };
        let mut s = String::new();
        if l.page_break_before {
            s.push_str("\\pagebb");
        }
        if l.column_break_before {
            s.push_str("\\column");
        }
        for (word, border) in [("\\brdrt", &l.border_top), ("\\brdrb", &l.border_bottom)] {
            if let Some(b) = border {
                s.push_str(word);
                self.border_words(b, &mut s);
                let _ = write!(s, "\\brsp{}", tw(b.space_pt).clamp(0, 620));
            }
        }
        if let Some(i) = l.shade.and_then(|c| self.color_index(c)) {
            let _ = write!(s, "\\cbpat{i}");
        }
        for t in l.tabs.iter().take(MAX_TABS) {
            match t.align {
                Align::Center => s.push_str("\\tqc"),
                Align::Right => s.push_str("\\tqr"),
                _ => {}
            }
            match t.leader {
                crate::model::TabLeader::None => {}
                crate::model::TabLeader::Line => s.push_str("\\tlul"),
                crate::model::TabLeader::Middle => {}
                crate::model::TabLeader::Dots => s.push_str("\\tldot"),
            }
            let _ = write!(s, "\\tx{}", tw(t.pos_pt).clamp(0, 31_680));
        }
        if let Some(v) = l.space_before_pt {
            let _ = write!(s, "\\sb{}", tw(v).clamp(0, 31_680));
        }
        if let Some(v) = l.space_after_pt {
            let _ = write!(s, "\\sa{}", tw(v).clamp(0, 31_680));
        }
        if let Some(v) = l.line_pt {
            let _ = write!(s, "\\sl-{}\\slmult0", tw(v).clamp(20, 31_680));
        } else if let Some(m) = l.line_times.filter(|m| m.is_finite()) {
            let _ = write!(
                s,
                "\\sl{}\\slmult1",
                (f64::from(m) * 240.0).round().clamp(24.0, 2400.0) as i64
            );
        }
        if let Some(v) = l.indent_left_pt {
            let _ = write!(s, "\\li{}", tw(v).clamp(-31_680, 31_680));
        }
        if let Some(v) = l.indent_right_pt {
            let _ = write!(s, "\\ri{}", tw(v).clamp(-31_680, 31_680));
        }
        if let Some(v) = l.first_line_pt {
            let _ = write!(s, "\\fi{}", tw(v).clamp(-31_680, 31_680));
        }
        s
    }

    /// The section words the header and footer need: where they are on the
    /// page in every section, and in the first one whether its first page is
    /// plain and what number it has.
    fn set_running(&mut self, r: &Running) {
        let places = format!(
            "\\headery{}\\footery{}",
            tw(r.header_pt).clamp(0, 31_680),
            tw(r.footer_pt).clamp(0, 31_680)
        );
        let mut first = places.clone();
        if r.first_page_plain {
            first.push_str("\\titlepg");
        }
        if r.first_number != 1 {
            let _ = write!(first, "\\pgnstarts{}\\pgnrestart", r.first_number);
        }
        self.running_first = first;
        self.running_rest = places;
    }

    /// The header's and footer's groups, and where they are on the page: each
    /// line with tab stops at the middle and the right of the text, and the
    /// page number as a field.
    fn running_groups(&mut self, r: &Running) -> String {
        let p = self.page;
        let width = (p.width_pt - p.margins_pt[1] - p.margins_pt[3]).max(36.0);
        let mut out = self.running_first.clone();
        out.push('\n');
        for (word, lines) in [("header", &r.header), ("footer", &r.footer)] {
            if lines.is_empty() {
                continue;
            }
            let _ = write!(out, "{{\\{word}");
            for line in lines {
                let mut look = line
                    .look
                    .as_ref()
                    .map(|l| self.run_words(l))
                    .unwrap_or_default();
                if line.style.contains(Style::BOLD) {
                    look.push_str("\\b");
                }
                if line.style.contains(Style::ITALIC) {
                    look.push_str("\\i");
                }
                let _ = write!(
                    out,
                    "\\pard\\plain\\tqc\\tx{}\\tqr\\tx{}{{{look}",
                    tw(width / 2.0),
                    tw(width)
                );
                if !look.is_empty() {
                    out.push(' ');
                }
                let bits = |bits: &[RunningBit], out: &mut String| {
                    for b in bits {
                        match b {
                            RunningBit::Text(t) => escape(t, out),
                            RunningBit::PageNumber => {
                                out.push_str("{\\field{\\*\\fldinst  PAGE }{\\fldrslt 1}}");
                            }
                        }
                    }
                };
                bits(&line.left, &mut out);
                if !line.center.is_empty() || !line.right.is_empty() {
                    out.push_str("\\tab ");
                    bits(&line.center, &mut out);
                }
                if !line.right.is_empty() {
                    out.push_str("\\tab ");
                    bits(&line.right, &mut out);
                }
                out.push_str("}\\par");
            }
            out.push_str("}\n");
        }
        if r.first_page_plain {
            out.push_str("{\\headerf\\pard\\plain\\par}{\\footerf\\pard\\plain\\par}\n");
        }
        out
    }

    /// The words of a span's look, for the group that holds its text.
    fn run_words(&mut self, look: &RunLook) -> String {
        let mut s = String::new();
        if let Some(font) = &look.font {
            let index = match self.fonts.iter().position(|(f, _)| f == font) {
                Some(i) => Some(i + 2),
                None if self.fonts.len() < MAX_FONTS => {
                    self.fonts.push((font.clone(), look.family));
                    Some(self.fonts.len() + 1)
                }
                None => None,
            };
            if let Some(i) = index {
                let _ = write!(s, "\\f{i}");
            }
        }
        if let Some(size) = look.size_pt {
            let half = (f64::from(size) * 2.0).round();
            if half.is_finite() {
                let _ = write!(s, "\\fs{}", half.clamp(2.0, 3276.0) as i64);
            }
        }
        if let Some(i) = look.color.and_then(|c| self.color_index(c)) {
            let _ = write!(s, "\\cf{i}");
        }
        if let Some(i) = look.shade.and_then(|c| self.color_index(c)) {
            let _ = write!(s, "\\chcbpat{i}");
        }
        if let Some(sp) = look.spacing_pt.filter(|s| s.is_finite()) {
            let _ = write!(s, "\\expndtw{}", tw(sp.clamp(-100.0, 100.0)));
        }
        s
    }

    /// Ends the part of the page set in the current columns and starts one
    /// set in `cols`.
    fn switch_columns(&mut self, cols: (u8, f32), out: &mut String) {
        let cols = (cols.0.clamp(1, MAX_COLUMNS), cols.1.max(0.0));
        if cols == self.cols {
            return;
        }
        let gap = tw(cols.1).clamp(0, 31_680);
        // A new section starts from the defaults: the header's and footer's
        // places are said again, and the first section's own words with it.
        let running = if out.is_empty() {
            self.running_first.clone()
        } else {
            self.running_rest.clone()
        };
        if out.is_empty() {
            let _ = writeln!(out, "\\sectd\\sbknone\\cols{}\\colsx{gap}{running}", cols.0);
        } else {
            if !out.ends_with("\\par\n") {
                out.push_str("\\pard\\sl20\\slmult0\\par\n");
            }
            let _ = writeln!(
                out,
                "\\sect\\sectd\\sbknone\\cols{}\\colsx{gap}{running}",
                cols.0
            );
        }
        self.cols = cols;
    }

    fn block(&mut self, block: &Block, ctx: &Ctx, out: &mut String) {
        let look = block.look();
        if let Some(cols) = look.and_then(|l| l.columns) {
            if !ctx.cell && !self.in_note && !self.in_float {
                self.switch_columns(cols, out);
            }
        }
        match block.plain() {
            Block::Styled { .. } => {}
            Block::Heading { level, content, id } => {
                let n = (*level).clamp(1, 6);
                let mut extra = format!("\\outlinelevel{}", n - 1);
                extra.push_str(&self.look_words(look));
                let align = look.and_then(|l| l.align).unwrap_or(Align::Left);
                self.para_start(Some(n), &extra, align, ctx, out);
                let mark = id.as_deref().filter(|i| !i.is_empty()).map(bookmark_name);
                if let Some(name) = &mark {
                    let _ = write!(out, "{{\\*\\bkmkstart {name}}}");
                }
                self.inlines(content, Style::empty(), false, out);
                if let Some(name) = &mark {
                    let _ = write!(out, "{{\\*\\bkmkend {name}}}");
                }
                out.push_str("\\par\n");
            }
            Block::Paragraph { content, align } => {
                let style = if ctx.note {
                    Some(STYLE_NOTE)
                } else if ctx.quote {
                    Some(STYLE_QUOTE)
                } else {
                    None
                };
                let align = look.and_then(|l| l.align).unwrap_or(*align);
                let align = if align == Align::Left {
                    ctx.align
                } else {
                    align
                };
                let extra = self.look_words(look);
                self.para_start(style, &extra, align, ctx, out);
                self.inlines(content, Style::empty(), false, out);
                out.push_str("\\par\n");
            }
            Block::List { ordered, items } => self.list(*ordered, items, ctx, out),
            Block::Table(table) => {
                if look.is_some_and(|l| l.page_break_before) && !ctx.cell {
                    out.push_str("\\pard\\pagebb\\sl20\\slmult0\\par\n");
                }
                self.table(table, ctx, out);
            }
            Block::Quote(inner) => {
                let inner_ctx = Ctx {
                    quote: true,
                    ..*ctx
                };
                self.blocks(inner, &inner_ctx, out);
            }
            Block::Code { text, .. } => {
                self.para_start(Some(STYLE_CODE), "\\f1", Align::Left, ctx, out);
                escape(text, out);
                out.push_str("\\par\n");
            }
            Block::Rule => {
                self.para_start(
                    None,
                    "\\brdrb\\brdrs\\brdrw10\\brsp20",
                    Align::Left,
                    ctx,
                    out,
                );
                out.push_str("\\par\n");
            }
            Block::PageBreak => {
                self.para_start(None, "", Align::Left, ctx, out);
                out.push_str("\\page\\par\n");
            }
        }
    }

    fn list(
        &mut self,
        ordered: Option<Ordered>,
        items: &[Vec<Block>],
        ctx: &Ctx,
        out: &mut String,
    ) {
        let level = ctx.level.min(8);
        let bullet = items
            .first()
            .and_then(|i| i.first())
            .and_then(|b| b.look())
            .and_then(|l| l.bullet)
            .filter(|c| !c.is_control() && ordered.is_none() && (*c as u32) <= 0xFFFF);
        self.lists.push((ordered, bullet));
        let ls = self.lists.len();
        let indent = 720 * (i32::from(level) + 1);
        let item_ctx = Ctx {
            level: level + 1,
            ..*ctx
        };
        for item in items {
            // A part of the page in other columns may start at an item.
            let cols = item.first().and_then(Block::look).and_then(|l| l.columns);
            if let Some(cols) = cols.filter(|_| !ctx.cell && !self.in_note && !self.in_float) {
                self.switch_columns(cols, out);
            }
            let mut props = format!("\\ls{ls}\\ilvl{level}\\fi-360\\li{indent}");
            let mut rest = item.as_slice();
            match item.first().map(|b| (b.look(), b.plain())) {
                Some((look, Block::Paragraph { content, align })) => {
                    props.push_str(&self.look_words(look));
                    let align = look.and_then(|l| l.align).unwrap_or(*align);
                    self.para_start(Some(STYLE_LIST), &props, align, ctx, out);
                    self.inlines(content, Style::empty(), false, out);
                    out.push_str("\\par\n");
                    rest = &item[1..];
                }
                _ => {
                    self.para_start(Some(STYLE_LIST), &props, Align::Left, ctx, out);
                    out.push_str("\\par\n");
                }
            }
            for block in rest {
                match (block.look(), block.plain()) {
                    (look, Block::Paragraph { content, align }) => {
                        let mut extra = format!("\\li{indent}");
                        extra.push_str(&self.look_words(look));
                        let align = look.and_then(|l| l.align).unwrap_or(*align);
                        self.para_start(Some(STYLE_CONTINUE), &extra, align, ctx, out);
                        self.inlines(content, Style::empty(), false, out);
                        out.push_str("\\par\n");
                    }
                    _ => self.block(block, &item_ctx, out),
                }
            }
        }
    }

    // -- tables -----------------------------------------------------------

    fn table(&mut self, table: &Table, ctx: &Ctx, out: &mut String) {
        if !table.caption.is_empty() {
            self.para_start(Some(STYLE_CAPTION), "", Align::Left, ctx, out);
            self.inlines(&table.caption, Style::empty(), false, out);
            out.push_str("\\par\n");
        }
        if ctx.cell {
            // RTF has no table in a cell that readers agree on: the cells'
            // paragraphs go into the enclosing cell.
            for cell in table.rows.iter().flatten() {
                self.blocks(&cell.blocks, ctx, out);
            }
            return;
        }
        let plan = layout(&table.rows);
        let keep: Vec<usize> = (0..plan.len())
            .filter(|&r| {
                !table.rows[r].is_empty()
                    || plan[r].cells.iter().any(|c| matches!(c, Placed::Cont(_)))
            })
            .collect();
        if keep.is_empty() {
            return;
        }
        if out.ends_with("\\row\n") {
            out.push_str("\\pard\\par\n");
        }
        let ncols = plan.iter().map(|r| r.width).max().unwrap_or(0).max(1);
        let look = table.look.as_deref();
        let total = look
            .and_then(|l| l.width_pt)
            .map(tw)
            .filter(|w| *w > 0)
            .map_or_else(|| self.text_width_twips(), |w| w.min(31_680));
        let widths: Vec<i64> = if table.widths.len() == ncols
            && table.widths.iter().all(|w| *w > 0.0 && w.is_finite())
        {
            let sum: f32 = table.widths.iter().sum();
            table
                .widths
                .iter()
                .map(|w| ((f64::from(*w / sum)) * total as f64).round().max(1.0) as i64)
                .collect()
        } else {
            vec![(total / ncols as i64).max(1); ncols]
        };
        let mut edges = Vec::with_capacity(ncols);
        let indent = look
            .and_then(|l| l.indent_pt)
            .map_or(0, |i| tw(i).clamp(-31_680, 31_680));
        let gap = look
            .and_then(|l| l.cell_pad_pt)
            .map_or(108, |p| tw(p).clamp(0, 1440));
        // The cell of the model that each merge from above started at, by
        // grid column, for the look of the cells it covers.
        let mut origin: HashMap<usize, (usize, usize)> = HashMap::new();
        let mut at = indent;
        for w in &widths {
            at += w;
            edges.push(at);
        }
        let cell_ctx = Ctx { cell: true, ..*ctx };
        for r in keep {
            let row = &plan[r];
            let _ = write!(out, "\\trowd\\trgaph{gap}\\trleft{indent}");
            if r < table.head_rows {
                out.push_str("\\trhdr");
            }
            if let Some(h) = look
                .and_then(|l| l.row_heights_pt.get(r))
                .map(|h| tw(*h))
                .filter(|h| *h > 0)
            {
                let _ = write!(out, "\\trrh{}", h.min(31_680));
            }
            // The row's definition: one edge for every grid column.
            let mut col = 0usize;
            let mut spans = Vec::with_capacity(row.cells.len());
            for placed in &row.cells {
                let (span, down) = match placed {
                    Placed::Cell(i) => {
                        let cell = &table.rows[r][*i];
                        (
                            (cell.col_span.clamp(1, 63) as usize)
                                .min(ncols.saturating_sub(col).max(1)),
                            if cell.row_span > 1 { "\\clvmgf" } else { "" },
                        )
                    }
                    Placed::Cont(span) => (*span, "\\clvmrg"),
                    Placed::Pad => (1, ""),
                };
                let source = match placed {
                    Placed::Cell(i) => {
                        origin.insert(col, (r, *i));
                        Some((r, *i))
                    }
                    Placed::Cont(_) => origin.get(&col).copied(),
                    Placed::Pad => None,
                };
                let sides = match look {
                    Some(l) => {
                        let cell = source
                            .and_then(|(r, i)| l.cells.get(r).and_then(|c| c.get(i)))
                            .copied()
                            .unwrap_or_default();
                        Some(self.cell_look_words(&cell))
                    }
                    None => None,
                };
                for c in 0..span {
                    let across = match (span > 1, c) {
                        (false, _) => "",
                        (true, 0) => "\\clmgf",
                        (true, _) => "\\clmrg",
                    };
                    let edge = edges[(col + c).min(ncols - 1)];
                    let sides = sides.as_deref().unwrap_or(
                        "\\clbrdrt\\brdrs\\brdrw10\\clbrdrl\\brdrs\\brdrw10\
                         \\clbrdrb\\brdrs\\brdrw10\\clbrdrr\\brdrs\\brdrw10",
                    );
                    let _ = write!(out, "{across}{down}{sides}\\cellx{edge}");
                }
                spans.push(span);
                col += span;
            }
            out.push('\n');
            for (placed, span) in row.cells.iter().zip(&spans) {
                match placed {
                    Placed::Cell(i) => self.cell(&table.rows[r][*i], &cell_ctx, out),
                    _ => out.push_str("\\pard\\intbl\\cell\n"),
                }
                for _ in 1..*span {
                    out.push_str("\\pard\\intbl\\cell\n");
                }
            }
            out.push_str("\\row\n");
        }
    }

    /// A cell's borders and shading. A side without a border is left out:
    /// Word draws a side written as `\brdrnil` with a line.
    fn cell_look_words(&mut self, cell: &CellLook) -> String {
        let mut s = String::new();
        for (word, b) in [
            ("\\clbrdrt", cell.top),
            ("\\clbrdrl", cell.left),
            ("\\clbrdrb", cell.bottom),
            ("\\clbrdrr", cell.right),
        ] {
            if let Some(b) = b {
                s.push_str(word);
                self.border_words(&b, &mut s);
            }
        }
        if let Some(i) = cell.shade.and_then(|c| self.color_index(c)) {
            let _ = write!(s, "\\clcbpat{i}");
        }
        s
    }

    fn cell(&mut self, cell: &Cell, ctx: &Ctx, out: &mut String) {
        let start = out.len();
        let cell_ctx = Ctx {
            align: cell.align,
            level: 0,
            ..*ctx
        };
        self.blocks(&cell.blocks, &cell_ctx, out);
        if out.len() > start && out.ends_with("\\par\n") {
            out.truncate(out.len() - "\\par\n".len());
            out.push_str("\\cell\n");
        } else {
            out.push_str("\\pard\\intbl\\cell\n");
        }
    }

    // -- inlines ----------------------------------------------------------

    fn inlines(&mut self, inlines: &[Inline], extra: Style, in_link: bool, out: &mut String) {
        for inline in inlines {
            match inline {
                Inline::Float(f) => {
                    if self.in_note || self.in_float {
                        let shown = f.as_inlines();
                        self.inlines(&shown, extra, in_link, out);
                    } else {
                        self.float(f, out);
                    }
                }
                Inline::Span { look, content } => {
                    let words = self.run_words(look);
                    let saved = (self.in_span, self.span_color);
                    self.in_span = true;
                    self.span_color = look.color.is_some() || saved.1;
                    if words.is_empty() {
                        self.inlines(content, extra, in_link, out);
                    } else {
                        let _ = write!(out, "{{{words} ");
                        self.inlines(content, extra, in_link, out);
                        out.push('}');
                    }
                    (self.in_span, self.span_color) = saved;
                }
                Inline::Text { text, style } => {
                    let style = *style | extra;
                    let mut words = String::new();
                    if self.in_span {
                        // A span's look is the whole look: a heading's bold is
                        // not added to it.
                        if !style.contains(Style::BOLD) {
                            words.push_str("\\b0");
                        }
                        if !style.contains(Style::ITALIC) {
                            words.push_str("\\i0");
                        }
                    }
                    // A link with a look of its own is underlined only where
                    // the look says so.
                    if in_link {
                        if !self.span_color {
                            words.push_str("\\cf1");
                        }
                        if !style.contains(Style::UNDERLINE) && !self.in_span {
                            words.push_str("\\ul");
                        }
                    }
                    for (bit, word) in [
                        (Style::CODE, "\\f1"),
                        (Style::BOLD, "\\b"),
                        (Style::ITALIC, "\\i"),
                        (Style::UNDERLINE, "\\ul"),
                        (Style::STRIKE, "\\strike"),
                        (Style::SUP, "\\super"),
                        (Style::SMALLCAPS, "\\scaps"),
                    ] {
                        if style.contains(bit) {
                            words.push_str(word);
                        }
                    }
                    if style.contains(Style::SUB) && !style.contains(Style::SUP) {
                        words.push_str("\\sub");
                    }
                    if words.is_empty() {
                        escape(text, out);
                    } else {
                        let _ = write!(out, "{{{words} ");
                        escape(text, out);
                        out.push('}');
                    }
                }
                Inline::Link { href, content } => {
                    let target = if in_link { None } else { clean_href(href) };
                    match target {
                        Some(t) => {
                            out.push_str("{\\field{\\*\\fldinst{HYPERLINK ");
                            match t.strip_prefix('#') {
                                Some(anchor) => {
                                    let _ = write!(out, "\\\\l \"{}\"", bookmark_name(anchor));
                                }
                                None => {
                                    out.push('"');
                                    escape(&t.replace('"', "%22"), out);
                                    out.push('"');
                                }
                            }
                            out.push_str("}}{\\fldrslt{");
                            self.inlines(content, extra, true, out);
                            out.push_str("}}}");
                        }
                        None => self.inlines(content, extra, in_link, out),
                    }
                }
                Inline::Image {
                    media,
                    alt,
                    width_pt,
                    height_pt,
                } => self.image(*media, alt, *width_pt, *height_pt, out),
                Inline::Break => out.push_str("\\line "),
                Inline::Note(blocks) => self.note(blocks, out),
                Inline::Anchor(name) => {
                    let name = bookmark_name(name);
                    let _ = write!(out, "{{\\*\\bkmkstart {name}}}{{\\*\\bkmkend {name}}}");
                }
            }
        }
    }

    fn note(&mut self, blocks: &[Block], out: &mut String) {
        if self.in_note {
            // A note inside a note has nowhere to go; its text stays inline.
            out.push('[');
            escape(&plain_blocks(blocks), out);
            out.push(']');
            return;
        }
        self.in_note = true;
        out.push_str("{\\super\\chftn}{\\footnote ");
        self.marker = true;
        let ctx = Ctx {
            note: true,
            ..Ctx::default()
        };
        self.blocks(blocks, &ctx, out);
        if self.marker {
            self.marker = false;
            self.para_start(Some(STYLE_NOTE), "", Align::Left, &ctx, out);
            out.push_str("\\par\n");
        }
        out.push('}');
        self.in_note = false;
    }

    // -- pictures ---------------------------------------------------------

    /// A float as a shape anchored to the paragraph it is in, set where it
    /// says on the page.
    fn float(&mut self, f: &Float, out: &mut String) {
        let twips = |pt: f32| {
            let v = f64::from(pt) * 20.0;
            if v.is_finite() {
                (v.round() as i64).clamp(-31_680_000, 31_680_000)
            } else {
                0
            }
        };
        let (mut x, mut y, mut w, mut h) =
            (f.x_pt, f.y_pt, f.width_pt.max(0.0), f.height_pt.max(0.0));
        let turn = f.turn_deg.rem_euclid(360.0);
        // A turned line of text is drawn as WordArt, its box as tall as the
        // letters above the baseline.
        if let FloatContent::Text(blocks) = &f.content {
            if f.turn_deg.abs() > 0.01 {
                if let Some(size) = first_look(blocks)
                    .and_then(|l| l.size_pt)
                    .filter(|s| *s > 0.0 && *s < h)
                {
                    let cy = y + h / 2.0;
                    h = 0.75 * size;
                    y = cy - h / 2.0;
                }
            }
        }
        // Word gives a shape turned nearer upright than flat the box it
        // would have turned a quarter: its middle, its width and height
        // swapped.
        if (45.0..135.0).contains(&turn) || (225.0..315.0).contains(&turn) {
            let (cx, cy) = (x + w / 2.0, y + h / 2.0);
            std::mem::swap(&mut w, &mut h);
            (x, y) = (cx - w / 2.0, cy - h / 2.0);
        }
        // What the shape is, before its text.
        let mut props = String::new();
        let mut text = String::new();
        match &f.content {
            FloatContent::Picture { media, .. } => {
                let mut pict = String::new();
                self.image(*media, "", Some(w), Some(h), &mut pict);
                if !pict.starts_with("{\\pict") {
                    return;
                }
                let _ = write!(
                    props,
                    "{{\\sp{{\\sn shapeType}}{{\\sv 75}}}}{{\\sp{{\\sn fLine}}{{\\sv 0}}}}{{\\sp{{\\sn pib}}{{\\sv {pict}}}}}"
                );
            }
            FloatContent::Line { color, width_pt } => {
                let colorref =
                    u32::from(color[0]) | (u32::from(color[1]) << 8) | (u32::from(color[2]) << 16);
                let _ = write!(
                    props,
                    "{{\\sp{{\\sn shapeType}}{{\\sv 20}}}}{{\\sp{{\\sn lineColor}}{{\\sv {colorref}}}}}\
                     {{\\sp{{\\sn lineWidth}}{{\\sv {}}}}}",
                    ((f64::from(*width_pt) * 12700.0).round() as i64).clamp(0, 20_000_000)
                );
            }
            FloatContent::Text(blocks) if f.turn_deg.abs() > 0.01 => {
                // Word turns a text box but not its text: a turned line is
                // WordArt, its text drawn to fill the box, in the look of its
                // first span.
                let look = first_look(blocks).unwrap_or_default();

                let color = look.color.unwrap_or([0, 0, 0]);
                let colorref =
                    u32::from(color[0]) | (u32::from(color[1]) << 8) | (u32::from(color[2]) << 16);
                let mut words = String::new();
                escape(&plain_blocks(blocks), &mut words);
                let mut font = String::new();
                escape(look.font.as_deref().unwrap_or("Arial"), &mut font);
                let _ = write!(
                    props,
                    "{{\\sp{{\\sn shapeType}}{{\\sv 136}}}}{{\\sp{{\\sn gtextUNICODE}}{{\\sv {words}}}}}\
                     {{\\sp{{\\sn gtextFont}}{{\\sv {font}}}}}{{\\sp{{\\sn fGtext}}{{\\sv 1}}}}\
                     {{\\sp{{\\sn fillColor}}{{\\sv {colorref}}}}}{{\\sp{{\\sn fFilled}}{{\\sv 1}}}}{{\\sp{{\\sn fLine}}{{\\sv 0}}}}\
                     {{\\sp{{\\sn rotation}}{{\\sv {}}}}}",
                    (f64::from(turn) * 65536.0).round() as i64
                );
            }
            FloatContent::Text(blocks) => {
                let ctx = Ctx {
                    quote: false,
                    note: false,
                    cell: false,
                    align: Align::Left,
                    level: 0,
                };
                let saved = self.in_float;
                self.in_float = true;
                self.blocks(blocks, &ctx, &mut text);
                self.in_float = saved;
                let turned = f.turn_deg.abs() > 0.01;
                let _ = write!(
                    props,
                    "{{\\sp{{\\sn shapeType}}{{\\sv 202}}}}{{\\sp{{\\sn fFilled}}{{\\sv 0}}}}{{\\sp{{\\sn fLine}}{{\\sv 0}}}}\
                     {{\\sp{{\\sn dxTextLeft}}{{\\sv 0}}}}{{\\sp{{\\sn dyTextTop}}{{\\sv 0}}}}\
                     {{\\sp{{\\sn dxTextRight}}{{\\sv 0}}}}{{\\sp{{\\sn dyTextBottom}}{{\\sv 0}}}}\
                     {{\\sp{{\\sn WrapText}}{{\\sv {}}}}}{{\\sp{{\\sn fFitShapeToText}}{{\\sv {}}}}}",
                    if turned { 2 } else { 0 },
                    u8::from(!turned)
                );
                if turned {
                    let _ = write!(
                        props,
                        "{{\\sp{{\\sn rotation}}{{\\sv {}}}}}",
                        (f64::from(turn) * 65536.0).round() as i64
                    );
                }
            }
        }
        self.shapes += 1;
        let n = self.shapes;
        let behind = u8::from(f.behind);
        let _ = write!(
            out,
            "{{\\shp{{\\*\\shpinst\\shpleft{}\\shptop{}\\shpright{}\\shpbottom{}\\shpfhdr0\
             \\shpbxpage\\shpbxignore\\shpbypage\\shpbyignore\\shpwr3\\shpwrk0\\shpfblwtxt{behind}\\shpz{n}\\shplid{}\n\
             {{\\sp{{\\sn posrelh}}{{\\sv 1}}}}{{\\sp{{\\sn posrelv}}{{\\sv 1}}}}{{\\sp{{\\sn fBehindDocument}}{{\\sv {behind}}}}}{props}",
            twips(x),
            twips(y),
            twips(x + w),
            twips(y + h),
            1024 + n
        );
        if !text.is_empty() {
            let _ = write!(out, "{{\\shptxt {text}}}");
        }
        out.push_str("}}");
    }

    /// The bytes to write for a picture, and whether they are JPEG. `None`
    /// for a vector picture or one that does not decode.
    fn picture(&mut self, id: MediaId) -> Option<Rc<Embedded>> {
        if let Some(found) = self.pictures.get(&id) {
            return found.clone();
        }
        // Past the cap the document is refused, so no more pictures are
        // converted; after a cancel none are either.
        if self.too_large || self.cancelled {
            return None;
        }
        if (self.cancel)() {
            self.cancelled = true;
            return None;
        }
        let found = self
            .media
            .get(id)
            .and_then(|item| match item.mime.as_str() {
                "image/png" => Some(Rc::new((false, item.bytes.clone()))),
                "image/jpeg" => Some(Rc::new((true, item.bytes.clone()))),
                mime if mime.starts_with("image/svg") => None,
                _ => {
                    let img = image::load_from_memory(&item.bytes).ok()?;
                    let mut png = Cursor::new(Vec::new());
                    img.write_to(&mut png, image::ImageFormat::Png).ok()?;
                    Some(Rc::new((false, png.into_inner())))
                }
            });
        self.pictures.insert(id, found.clone());
        found
    }

    fn image(
        &mut self,
        id: MediaId,
        alt: &str,
        width: Option<f32>,
        height: Option<f32>,
        out: &mut String,
    ) {
        let fallback = |out: &mut String| escape(alt, out);
        let Some(picture) = self.picture(id) else {
            return fallback(out);
        };
        let (jpeg, bytes) = (picture.0, &picture.1);
        self.picture_bytes = self.picture_bytes.saturating_add(bytes.len() as u64);
        if self.picture_bytes > self.max_picture_bytes {
            self.too_large = true;
            return fallback(out);
        }
        let Some((px, py)) = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()
            .and_then(|r| r.into_dimensions().ok())
            .filter(|(w, h)| *w > 0 && *h > 0)
        else {
            return fallback(out);
        };
        let aspect = py as f32 / px as f32;
        let (w, h) = match (width.filter(|w| *w > 0.0), height.filter(|h| *h > 0.0)) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, w * aspect),
            (None, Some(h)) => (h / aspect, h),
            (None, None) => {
                let (w, h) = (px as f32 * 0.75, py as f32 * 0.75);
                let max = (self.text_width_twips() as f32 / 20.0).max(1.0);
                if w > max {
                    (max, max * aspect)
                } else {
                    (w, h)
                }
            }
        };
        let twips = |pt: f32| ((f64::from(pt) * 20.0).round() as i64).clamp(1, 31_680_000);
        out.push_str("{\\pict");
        if !alt.is_empty() {
            out.push_str("{\\*\\picprop{\\sp{\\sn wzDescription}{\\sv ");
            escape(alt, out);
            out.push_str("}}}");
        }
        let _ = writeln!(
            out,
            "\\picw{px}\\pich{py}\\picwgoal{}\\pichgoal{}{}",
            twips(w),
            twips(h),
            if jpeg { "\\jpegblip" } else { "\\pngblip" }
        );
        for line in bytes.chunks(64) {
            for b in line {
                let _ = write!(out, "{b:02x}");
            }
            out.push('\n');
        }
        out.push('}');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A solid-colour GIF: a few KB that becomes a larger PNG once converted.
    fn gif(side: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(side, side, image::Rgba([10, 120, 200, 255]));
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut out, image::ImageFormat::Gif)
            .unwrap();
        out.into_inner()
    }

    fn references(media_bytes: Vec<u8>, count: usize) -> Document {
        let mut doc = Document::default();
        let id = doc.media.add("image/gif", media_bytes, "a.gif");
        let image = || Inline::Image {
            media: id,
            alt: "a".into(),
            width_pt: Some(40.0),
            height_pt: Some(40.0),
        };
        doc.blocks = vec![Block::Paragraph {
            content: (0..count).map(|_| image()).collect(),
            align: Align::Left,
        }];
        doc
    }

    #[test]
    fn pictures_that_grow_when_converted_are_charged_as_written() {
        let source = gif(1500);
        let one = write_rtf_capped(&references(source.clone(), 1), u64::MAX, &|| false).unwrap();
        // The hex text of one picture is twice its PNG bytes.
        let png = one.len() as u64 / 2;
        assert!(png > source.len() as u64, "{png} is not above the GIF");
        // A cap that the source bytes of 40 references pass, and the PNG
        // bytes of 40 do not.
        let cap = source.len() as u64 * 40;
        assert!(png * 40 > cap);
        let doc = references(source, 40);
        assert!(matches!(
            write_rtf_capped(&doc, cap, &|| false),
            Err(Error::TooLarge(_))
        ));
        // The same document is written when the cap is large enough.
        assert!(write_rtf_capped(&doc, png * 40, &|| false).is_ok());
    }

    /// Distinct GIFs, each referenced once.
    fn distinct(count: u32) -> Document {
        let mut doc = Document::default();
        let mut content = Vec::new();
        for n in 0..count {
            let img = image::RgbaImage::from_pixel(
                400,
                400,
                image::Rgba([(n % 251) as u8, (n / 251) as u8, 7, 255]),
            );
            let mut out = Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(img)
                .write_to(&mut out, image::ImageFormat::Gif)
                .unwrap();
            let id = doc.media.add("image/gif", out.into_inner(), "a.gif");
            content.push(Inline::Image {
                media: id,
                alt: "a".into(),
                width_pt: Some(40.0),
                height_pt: Some(40.0),
            });
        }
        doc.blocks = vec![Block::Paragraph {
            content,
            align: Align::Left,
        }];
        doc
    }

    #[test]
    fn no_picture_is_converted_once_the_cap_is_passed() {
        let doc = distinct(60);
        let one = write_rtf_capped(&distinct(1), u64::MAX, &|| false).unwrap();
        // The cap passes after about three pictures.
        let cap = one.len() as u64 / 2 * 3;
        let polls = std::cell::Cell::new(0u32);
        let start = std::time::Instant::now();
        let result = write_rtf_capped(&doc, cap, &|| {
            polls.set(polls.get() + 1);
            false
        });
        assert!(matches!(result, Err(Error::TooLarge(_))));
        // One poll before each conversion, and the conversions stop at the cap.
        assert!(polls.get() <= 5, "{} conversions", polls.get());
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn a_cancelled_write_stops_converting_pictures() {
        let polls = std::cell::Cell::new(0u32);
        let result = write_rtf_capped(&distinct(30), u64::MAX, &|| {
            polls.set(polls.get() + 1);
            polls.get() > 2
        });
        assert!(matches!(result, Err(Error::Cancelled)));
        assert_eq!(polls.get(), 3);
    }

    fn rtf(blocks: Vec<Block>) -> String {
        let doc = Document {
            blocks,
            ..Document::default()
        };
        String::from_utf8(write_rtf(&doc).unwrap()).unwrap()
    }

    fn text(t: &str) -> Vec<Inline> {
        vec![Inline::Text {
            text: t.to_owned(),
            style: Style::empty(),
        }]
    }

    fn para(content: Vec<Inline>) -> Block {
        Block::Paragraph {
            content,
            align: Align::Left,
        }
    }

    fn styled(look: BlockLook, block: Block) -> Block {
        Block::Styled {
            look: Box::new(look),
            block: Box::new(block),
        }
    }

    #[test]
    fn a_styled_paragraph_gets_its_look() {
        let look = BlockLook {
            align: Some(Align::Center),
            space_before_pt: Some(6.0),
            space_after_pt: Some(3.0),
            line_pt: Some(12.0),
            first_line_pt: Some(-18.0),
            tabs: vec![crate::model::TabStop {
                pos_pt: 100.0,
                align: Align::Right,
                leader: crate::model::TabLeader::Line,
            }],
            border_bottom: Some(Border {
                width_pt: 1.0,
                color: [255, 0, 0],
                space_pt: 1.0,
            }),
            ..BlockLook::default()
        };
        let out = rtf(vec![styled(look, para(text("x")))]);
        for word in [
            "\\qc",
            "\\sb120",
            "\\sa60",
            "\\sl-240\\slmult0",
            "\\fi-360",
            "\\tqr\\tlul\\tx2000",
            "\\brdrb\\brdrs\\brdrw20\\brdrcf2\\brsp20",
        ] {
            assert!(out.contains(word), "{word} missing: {out}");
        }
        assert!(out.contains("\\colortbl;\\red5\\green99\\blue193;\\red255\\green0\\blue0;}"));
    }

    #[test]
    fn a_span_gets_its_font_size_and_colour() {
        let span = Inline::Span {
            look: Box::new(RunLook {
                font: Some("Arial".to_owned()),
                family: FontKind::Sans,
                size_pt: Some(10.5),
                color: Some([1, 2, 3]),
                shade: None,
                spacing_pt: None,
            }),
            content: text("hi"),
        };
        let out = rtf(vec![para(vec![span])]);
        assert!(out.contains("{\\fonttbl{\\f0\\froman"));
        assert!(out.contains("{\\f2\\fswiss\\fcharset0 Arial;}}"));
        assert!(out.contains("{\\f2\\fs21\\cf2 {\\b0\\i0 hi}}"), "{out}");
        assert!(out.contains("\\red1\\green2\\blue3;}"));
    }

    #[test]
    fn a_table_with_a_look_gets_its_borders() {
        let border = Border {
            width_pt: 0.5,
            color: [0, 0, 0],
            space_pt: 0.0,
        };
        let cell = Cell {
            blocks: vec![para(text("a"))],
            ..Cell::default()
        };
        let table = Table {
            rows: vec![vec![cell]],
            look: Some(Box::new(crate::model::TableLook {
                indent_pt: Some(10.0),
                cell_pad_pt: Some(2.0),
                row_heights_pt: vec![20.0],
                cells: vec![vec![CellLook {
                    bottom: Some(border),
                    shade: Some([9, 9, 9]),
                    ..CellLook::default()
                }]],
                ..crate::model::TableLook::default()
            })),
            ..Table::default()
        };
        let out = rtf(vec![Block::Table(table)]);
        assert!(out.contains("\\trgaph40\\trleft200\\trrh400"), "{out}");
        assert!(
            !out.contains("\\clbrdrt") && !out.contains("\\brdrnil"),
            "{out}"
        );
        assert!(
            out.contains("\\clbrdrb\\brdrs\\brdrw10\\brdrcf2\\clcbpat3\\cellx"),
            "{out}"
        );
    }

    #[test]
    fn columns_start_and_end_a_section() {
        let cols = |n| BlockLook {
            columns: Some((n, 18.0)),
            ..BlockLook::default()
        };
        let out = rtf(vec![
            styled(cols(2), para(text("a"))),
            styled(cols(1), para(text("b"))),
        ]);
        assert!(out.contains("\\sectd\\sbknone\\cols2\\colsx360\n"));
        assert!(out.contains("\\sect\\sectd\\sbknone\\cols1\\colsx360\n"));
    }

    #[test]
    fn a_bullet_the_source_drew_is_the_list_bullet() {
        let look = BlockLook {
            bullet: Some('\u{2013}'),
            ..BlockLook::default()
        };
        let list = Block::List {
            ordered: None,
            items: vec![vec![styled(look, para(text("a")))]],
        };
        assert!(rtf(vec![list]).contains("\\leveltext\\'01\\u8211 ?;"));
    }

    #[test]
    fn a_document_without_looks_writes_no_look() {
        let out = rtf(vec![para(text("plain"))]);
        assert!(out.contains("{\\fonttbl{\\f0\\froman\\fcharset0 Times New Roman;}{\\f1\\fmodern\\fcharset0 Consolas;}}\n"));
        assert!(out.contains("{\\colortbl;\\red5\\green99\\blue193;}\n"));
        assert!(out.ends_with("\\pard\\plain plain\\par\n}\n"), "{out}");
        let body = &out[out.find("\\paperw").unwrap()..];
        for word in ["\\sb", "\\sl", "\\cf2", "\\sect", "\\brdrcf"] {
            assert!(!body.contains(word), "{word}");
        }
    }
}
