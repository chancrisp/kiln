//! The Typst markup that a [`Document`] becomes.
//!
//! Every piece of document text reaches the markup as a string literal made
//! by [`lit`], so no character of a document can be read as Typst syntax. The
//! rest of the markup is fixed text and numbers that this file formats.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Cursor;

use crate::error::{Error, Result};
use crate::limits::{
    MAX_PDF_BLOCKS, MAX_PDF_CELLS, MAX_PDF_DECODED_PIXELS, MAX_PDF_PICTURE_PIXELS,
    MAX_PDF_TEXT_BYTES, PDF_PICTURE_DPI,
};
use crate::media::{extension_for_mime, MAX_PIXELS};
use crate::model::{Align, Block, Document, Inline, MediaId, NumStyle, Ordered, PageSetup, Style};
use crate::write::docx::paper_for_locale;
use crate::write::{plain_blocks, plain_inlines};

/// The fonts of the body text, in the order they are tried. Typst falls back
/// to any installed font for a character that none of them has.
macro_rules! body_fonts {
    () => {
        "(\"Calibri\", \"Segoe UI\", \"Segoe UI Historic\", \"Nirmala UI\", \"Microsoft YaHei UI\", \"Yu Gothic UI\", \"Malgun Gothic\", \"Segoe UI Symbol\", \"Segoe UI Emoji\")"
    };
}

/// The look of every page, ahead of the document's own page setup.
pub(super) const PREAMBLE: &str = concat!(
    "#set text(font: ",
    body_fonts!(),
    ", size: 11pt, fallback: true)
",
    "#set par(justify: false)
",
    "#show heading: set text(font: ",
    body_fonts!(),
    ")
",
    "#show raw: set text(font: (\"Cascadia Mono\", \"Consolas\"), size: 0.9em)
",
    "#show raw.where(block: true): block.with(fill: luma(244), inset: 8pt, radius: 2pt, width: 100%)
",
    "#set table(stroke: 0.5pt + luma(150), inset: 5pt)
",
    "#show table.header: set text(weight: \"bold\")
",
);

/// Columns past which a table's section goes on a landscape page.
const LANDSCAPE_COLUMNS: usize = 8;
/// The size of body text, in points.
const BODY_PT: f32 = 11.0;
/// The size that wide tables stop shrinking at, in points.
const MIN_TABLE_PT: f32 = 7.0;
/// The pixel size in points: a picture with no size is shown at 96 dpi.
const PX_PT: f32 = 0.75;

/// Writes `s` as a Typst string literal. A backslash and a quote are
/// escaped, a tab or a line end becomes a space, and every other control
/// character is dropped.
pub(super) fn lit(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\t' | '\n' | '\r' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Writes the text of a code block as a string literal. Line ends and tabs
/// are kept, as escapes; other control characters are dropped.
fn lit_code(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// FNV-1a, 64 bits. Its value is fixed, so a label and a document identifier
/// are the same on every run and every Rust version.
pub(super) struct Fnv(u64);

impl Fnv {
    pub(super) fn new() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }

    pub(super) fn update(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    pub(super) fn finish(&self) -> u64 {
        self.0
    }
}

fn hash_of(s: &str) -> u64 {
    let mut h = Fnv::new();
    h.update(s.as_bytes());
    h.finish()
}

/// The label that an anchor name becomes: its letters and digits, lowered,
/// and a hash of the whole name, so that two names never share a label.
fn label(name: &str) -> String {
    let mut clean = String::new();
    for c in name.chars() {
        if clean.len() >= 24 {
            break;
        }
        if c.is_ascii_alphanumeric() {
            clean.push(c.to_ascii_lowercase());
        } else if !clean.ends_with('-') {
            clean.push('-');
        }
    }
    format!("l-{}-{:016x}", clean.trim_matches('-'), hash_of(name))
}

/// The address with each space and each byte outside ASCII written as `%XX`,
/// so that the PDF holds an address that every viewer reads the same way.
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_graphic() {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// The target of a link that may be written, or `None`.
fn outside_target(href: &str) -> Option<String> {
    let h: String = href.chars().filter(|c| !c.is_control()).collect();
    let h = h.trim();
    let lower = h.to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|p| lower.starts_with(p))
        .then(|| percent_encode(h))
}

/// Whether the first letter of `text` belongs to a right-to-left script.
fn starts_rtl(text: &str) -> bool {
    for c in text.chars() {
        if !c.is_alphabetic() {
            continue;
        }
        return matches!(c as u32,
            0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF);
    }
    false
}

/// What a picture's header says, read before it is decoded.
#[derive(Clone, Copy)]
struct Head {
    /// The picture's own size, which a picture with no size is shown at.
    width_px: u32,
    height_px: u32,
    format: image::ImageFormat,
}

/// A picture that the layout is given, and how much of it is kept.
#[derive(Clone, Copy)]
struct Kept {
    /// The extension of the file that the layout is given.
    ext: &'static str,
    /// The width in pixels of the copy the layout gets, and its pixels.
    width_px: u32,
    pixels: u64,
}

/// The caps of one run, which tests make small.
#[derive(Clone, Copy)]
pub(super) struct Caps {
    pub(super) blocks: u64,
    pub(super) text_bytes: u64,
    pub(super) picture_px: u64,
    pub(super) decoded_px: u64,
}

impl Caps {
    /// The caps in [`crate::limits`].
    pub(super) const LIMITS: Caps = Caps {
        blocks: MAX_PDF_BLOCKS,
        text_bytes: MAX_PDF_TEXT_BYTES,
        picture_px: MAX_PDF_PICTURE_PIXELS,
        decoded_px: MAX_PDF_DECODED_PIXELS,
    };
}

/// What [`generate`] makes: the Typst page, and the pictures that were scaled
/// down for it, by media id, in the form the layout is given them.
pub(super) struct Generated {
    pub(super) source: String,
    pub(super) scaled: HashMap<u32, Vec<u8>>,
    /// How many pictures were left out, with their alt text kept, because
    /// the document's pictures went past the pixel budgets.
    pub(super) left_out: usize,
}

/// The size of the space that content goes into.
#[derive(Clone, Copy)]
pub(super) struct Space {
    pub(super) width: f32,
    pub(super) height: f32,
    /// Inside a note, where a note cannot hold another note.
    pub(super) in_note: bool,
    /// How many quotes, lists and table cells enclose the content.
    pub(super) depth: usize,
}

/// Containers that may enclose one another. Typst stops at 64 levels of show
/// rules, and a quote or a table cell takes several, so a container nested
/// deeper than this is written as its content with no container around it.
pub(super) const MAX_NEST: usize = 10;

/// The state of one run of the generator.
pub(super) struct Gen<'a> {
    pub(super) doc: &'a Document,
    cancel: &'a dyn Fn() -> bool,
    /// Set when `cancel` said so while a picture was being kept.
    cancelled: bool,
    heads: HashMap<MediaId, Option<Head>>,
    kept: HashMap<MediaId, Option<Kept>>,
    caps: Caps,
    /// Pictures scaled down to their laid-out size, by media id.
    scaled: HashMap<u32, Vec<u8>>,
    /// Pixels decoded so far, and pixels the kept pictures hold.
    decoded_px: u64,
    kept_px: u64,
    /// Pictures left out for the budgets.
    left_out: usize,
    /// Set while one picture is being kept: the budgets refused it.
    dropped_for_budget: bool,
    defined: HashSet<String>,
    used: HashSet<String>,
    /// Set when a table turned out to hold more cells than the cap allows.
    /// Cells that the placed tables lay out, padding included.
    pub(super) laid: u64,
    /// Set when the placed tables hold more cells than the cap allows.
    pub(super) too_large: bool,
}

/// One thing that a walk over a document visits.
pub(super) enum Item<'a> {
    Block(&'a Block),
    Inline(&'a Inline),
}

/// Calls `f` on every block and inline of `blocks`, nested ones included. The
/// walk keeps its own stack, so no nesting can overflow the thread's.
pub(super) fn walk<'a>(blocks: &'a [Block], mut f: impl FnMut(Item<'a>)) {
    let mut stack: Vec<Item<'a>> = blocks.iter().rev().map(Item::Block).collect();
    while let Some(item) = stack.pop() {
        match item {
            Item::Block(b) => {
                f(Item::Block(b));
                match b {
                    Block::Heading { content, .. } | Block::Paragraph { content, .. } => {
                        stack.extend(content.iter().rev().map(Item::Inline));
                    }
                    Block::List { items, .. } => {
                        stack.extend(items.iter().flatten().rev().map(Item::Block));
                    }
                    Block::Quote(inner) => stack.extend(inner.iter().rev().map(Item::Block)),
                    Block::Styled { block, .. } => stack.push(Item::Block(block)),
                    Block::Table(t) => {
                        stack.extend(t.caption.iter().rev().map(Item::Inline));
                        stack.extend(
                            t.rows
                                .iter()
                                .flatten()
                                .flat_map(|c| c.blocks.iter())
                                .map(Item::Block)
                                .collect::<Vec<_>>()
                                .into_iter()
                                .rev(),
                        );
                    }
                    Block::Code { .. } | Block::Rule | Block::PageBreak => {}
                }
            }
            Item::Inline(i) => {
                f(Item::Inline(i));
                match i {
                    Inline::Link { content, .. } | Inline::Span { content, .. } => {
                        stack.extend(content.iter().rev().map(Item::Inline));
                    }
                    Inline::Note(inner) => stack.extend(inner.iter().rev().map(Item::Block)),
                    _ => {}
                }
            }
        }
    }
}

/// How many cells the tables of `blocks` lay out. A table counts its rows
/// times its widest row, if that is more than the cells it holds.
fn table_cells(blocks: &[Block]) -> u64 {
    let mut total: u64 = 0;
    walk(blocks, |item| {
        if let Item::Block(Block::Table(t)) = item {
            let held: u64 = t.rows.iter().map(|r| r.len() as u64).sum();
            let laid =
                (t.rows.len() as u64).saturating_mul(crate::sheet::table::column_count(t) as u64);
            total = total.saturating_add(held.max(laid));
        }
    });
    total
}

/// The most columns of any table in `blocks`.
fn widest_table(blocks: &[Block]) -> usize {
    let mut widest = 0;
    walk(blocks, |item| {
        if let Item::Block(Block::Table(t)) = item {
            widest = widest.max(crate::sheet::table::column_count(t));
        }
    });
    widest
}

/// A page that can be used, or `None`.
fn usable(page: PageSetup) -> Option<PageSetup> {
    let size_ok = |v: f32| v.is_finite() && (36.0..=14_400.0).contains(&v);
    let [t, r, b, l] = page.margins_pt;
    let small = page.width_pt.min(page.height_pt) / 3.0;
    let margin_ok = |v: f32| v.is_finite() && v >= 0.0 && v <= small;
    (size_ok(page.width_pt) && size_ok(page.height_pt) && [t, r, b, l].into_iter().all(margin_ok))
        .then_some(page)
}

/// Whether the language tag gives a language and a region that Typst takes.
fn language(tag: &str) -> Option<(String, Option<String>)> {
    let mut parts = tag.split(['-', '_']);
    let lang = parts.next()?;
    if !(2..=3).contains(&lang.len()) || !lang.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let region = parts
        .next()
        .filter(|r| r.len() == 2 && r.chars().all(|c| c.is_ascii_alphabetic()))
        .map(|r| r.to_ascii_uppercase());
    Some((lang.to_ascii_lowercase(), region))
}

/// How many blocks `blocks` hold, nested ones included, and how many bytes of
/// text.
fn blocks_and_text(blocks: &[Block]) -> (u64, u64) {
    let (mut count, mut text) = (0u64, 0u64);
    walk(blocks, |item| match item {
        Item::Block(b) => {
            count += 1;
            if let Block::Code { text: t, .. } = b {
                text += t.len() as u64;
            }
        }
        Item::Inline(Inline::Text { text: t, .. }) => text += t.len() as u64,
        Item::Inline(Inline::Image { alt, .. }) => text += alt.len() as u64,
        Item::Inline(_) => {}
    });
    (count, text)
}

/// Writes the Typst page for `doc`.
pub(super) fn generate(doc: &Document, cancel: &dyn Fn() -> bool) -> Result<Generated> {
    generate_with_cancel(doc, Caps::LIMITS, cancel)
}

#[cfg(test)]
pub(super) fn generate_with(doc: &Document, caps: Caps) -> Result<Generated> {
    generate_with_cancel(doc, caps, &|| false)
}

/// [`generate`] with its caps given. `cancel` is polled before each picture
/// is decoded, which is where the time goes.
pub(super) fn generate_with_cancel(
    doc: &Document,
    caps: Caps,
    cancel: &dyn Fn() -> bool,
) -> Result<Generated> {
    let flat = crate::model::without_floats(doc);
    let doc = flat.as_ref().unwrap_or(doc);
    if table_cells(&doc.blocks) > MAX_PDF_CELLS {
        return Err(Error::TooLarge(
            "the document has too many table cells to lay out as a PDF",
        ));
    }
    let (blocks, text) = blocks_and_text(&doc.blocks);
    if blocks > caps.blocks || text > caps.text_bytes {
        return Err(Error::TooLarge(
            "the document has too much text to lay out as a PDF",
        ));
    }
    let page = doc.page.and_then(usable).unwrap_or_else(paper_for_locale);
    let mut defined = HashSet::new();
    walk(&doc.blocks, |item| match item {
        Item::Block(Block::Heading { id: Some(id), .. }) => {
            defined.insert(label(id));
        }
        Item::Inline(Inline::Anchor(name)) => {
            defined.insert(label(name));
        }
        _ => {}
    });
    let mut g = Gen {
        doc,
        cancel,
        cancelled: false,
        heads: HashMap::new(),
        kept: HashMap::new(),
        caps,
        scaled: HashMap::new(),
        decoded_px: 0,
        kept_px: 0,
        left_out: 0,
        dropped_for_budget: false,
        defined,
        used: HashSet::new(),
        laid: 0,
        too_large: false,
    };

    let mut out = String::new();
    let mut set_document = Vec::new();
    if let Some(title) = doc.meta.title.as_deref().filter(|t| !t.is_empty()) {
        set_document.push(format!("title: {}", lit(title)));
    }
    let authors: Vec<String> = doc
        .meta
        .authors
        .iter()
        .filter(|a| !a.is_empty())
        .map(|a| lit(a))
        .collect();
    if !authors.is_empty() {
        set_document.push(format!("author: ({},)", authors.join(", ")));
    }
    if !set_document.is_empty() {
        let _ = writeln!(out, "#set document({})", set_document.join(", "));
    }
    if let Some((lang, region)) = doc.meta.language.as_deref().and_then(language) {
        match region {
            Some(r) => {
                let _ = writeln!(out, "#set text(lang: \"{lang}\", region: \"{r}\")");
            }
            None => {
                let _ = writeln!(out, "#set text(lang: \"{lang}\")");
            }
        }
    }
    out.push_str(PREAMBLE);
    let [top, right, bottom, left] = page.margins_pt;
    let _ = writeln!(
        out,
        "#set page(width: {:.2}pt, height: {:.2}pt, margin: (top: {top:.2}pt, right: {right:.2}pt, bottom: {bottom:.2}pt, left: {left:.2}pt))",
        page.width_pt, page.height_pt
    );

    // The sections are the runs of blocks between page breaks. A section with
    // a wide table goes on a landscape page.
    let mut sections: Vec<&[Block]> = doc
        .blocks
        .split(|b| matches!(b, Block::PageBreak))
        .filter(|s| !s.is_empty())
        .collect();
    if sections.is_empty() {
        sections.push(&[]);
    }
    for (n, section) in sections.iter().enumerate() {
        let wide = widest_table(section) > LANDSCAPE_COLUMNS;
        let flipped = wide && page.width_pt <= page.height_pt;
        let (w, h) = if flipped {
            (page.height_pt, page.width_pt)
        } else {
            (page.width_pt, page.height_pt)
        };
        let space = Space {
            width: (w - left - right).max(24.0),
            height: (h - top - bottom).max(24.0),
            in_note: false,
            depth: 0,
        };
        let _ = writeln!(out, "#page(flipped: {flipped})[",);
        if n == 0 {
            g.title(section, &mut out);
        }
        g.blocks(section, space, &mut out);
        out.push_str("]\n");
    }
    if g.too_large {
        return Err(Error::TooLarge(
            "the document has too many table cells to lay out as a PDF",
        ));
    }
    if g.cancelled {
        return Err(Error::Cancelled);
    }
    Ok(Generated {
        source: out,
        scaled: g.scaled,
        left_out: g.left_out,
    })
}

impl Gen<'_> {
    /// The document's title, when it is not already the first heading.
    fn title(&mut self, first_section: &[Block], out: &mut String) {
        let Some(title) = self.doc.meta.title.as_deref().map(str::trim) else {
            return;
        };
        if title.is_empty() || self.doc.meta.title_is_fallback {
            return;
        }
        if let Some(Block::Heading {
            level: 1, content, ..
        }) = first_section.first()
        {
            if plain_inlines(content).trim() == title {
                return;
            }
        }
        let rtl = if starts_rtl(title) {
            "#set text(dir: rtl)\n"
        } else {
            ""
        };
        let _ = write!(
            out,
            "#align(center)[{rtl}#text(size: 20pt, weight: \"bold\")[#{}]]\n#v(0.6em)\n\n",
            lit(title)
        );
    }

    pub(super) fn blocks(&mut self, blocks: &[Block], space: Space, out: &mut String) {
        for block in blocks {
            self.block(block, space, out);
        }
    }

    fn block(&mut self, block: &Block, space: Space, out: &mut String) {
        match block {
            Block::Heading { level, content, id } => {
                let body = self.inlines(content, space);
                if body.is_empty() {
                    return;
                }
                let dir = direction(&plain_inlines(content));
                let _ = write!(
                    out,
                    "#heading(level: {})[{dir}{body}]",
                    (*level).clamp(1, 6)
                );
                if let Some(id) = id {
                    self.attach_label(id, out);
                }
                out.push_str("\n\n");
            }
            Block::Paragraph { content, align } => {
                let body = self.inlines(content, space);
                if body.is_empty() {
                    return;
                }
                let dir = direction(&plain_inlines(content));
                match align {
                    Align::Left if dir.is_empty() => out.push_str(&body),
                    Align::Left => {
                        let _ = write!(out, "#[{dir}{body}]");
                    }
                    Align::Center => {
                        let _ = write!(out, "#align(center)[{dir}{body}]");
                    }
                    Align::Right => {
                        let _ = write!(out, "#align(right)[{dir}{body}]");
                    }
                    Align::Justify => {
                        let _ = write!(out, "#par(justify: true)[{dir}{body}]");
                    }
                }
                out.push_str("\n\n");
            }
            Block::List { ordered, items } => self.list(ordered.as_ref(), items, space, out),
            Block::Table(t) => self.table(t, space, out),
            Block::Styled { block, .. } => self.block(block, space, out),
            Block::Quote(inner) if space.depth >= MAX_NEST => self.blocks(inner, space, out),
            Block::Quote(inner) => {
                out.push_str("#quote(block: true)[\n");
                self.blocks(inner, deeper(space), out);
                out.push_str("]\n\n");
            }
            Block::Code { text, .. } => {
                let _ = write!(out, "#raw({}, block: true)\n\n", lit_code(text));
            }
            Block::Rule => out.push_str("#line(length: 100%)\n\n"),
            // A page break splits the document into sections before the
            // blocks are written, so one inside another block has no page to
            // break.
            Block::PageBreak => {}
        }
    }

    fn list(
        &mut self,
        ordered: Option<&Ordered>,
        items: &[Vec<Block>],
        space: Space,
        out: &mut String,
    ) {
        if items.is_empty() {
            return;
        }
        if space.depth >= MAX_NEST {
            for item in items {
                self.blocks(item, space, out);
            }
            return;
        }
        let space = deeper(space);
        match ordered {
            None => out.push_str("#list(\n"),
            Some(o) => {
                let numbering = match o.style {
                    NumStyle::Decimal => "1.",
                    NumStyle::LowerAlpha => "a.",
                    NumStyle::UpperAlpha => "A.",
                    NumStyle::LowerRoman => "i.",
                    NumStyle::UpperRoman => "I.",
                };
                let _ = writeln!(out, "#enum(start: {}, numbering: \"{numbering}\",", o.start);
            }
        }
        for item in items {
            out.push('[');
            self.blocks(item, space, out);
            out.push_str("],\n");
        }
        out.push_str(")\n\n");
    }

    /// Writes a label after the element just written, once per name.
    fn attach_label(&mut self, name: &str, out: &mut String) {
        let l = label(name);
        if self.used.insert(l.clone()) {
            let _ = write!(out, "<{l}>");
        }
    }

    /// The markup of some inlines, as a run of expressions that each start
    /// with `#`.
    pub(super) fn inlines(&mut self, items: &[Inline], space: Space) -> String {
        let mut out = String::new();
        for item in items {
            self.inline(item, space, &mut out);
        }
        out
    }

    fn inline(&mut self, item: &Inline, space: Space, out: &mut String) {
        match item {
            Inline::Float(_) => {} // Floats are made what they hold before a document gets here.
            Inline::Text { text, style } => styled(text, *style, out),
            Inline::Break => out.push_str("#linebreak()"),
            Inline::Span { content, .. } => {
                for i in content {
                    self.inline(i, space, out);
                }
            }
            Inline::Link { href, content } => {
                let body = self.inlines(content, space);
                if let Some(name) = href.trim().strip_prefix('#') {
                    let l = label(name);
                    if self.defined.contains(&l) && !body.is_empty() {
                        let _ = write!(out, "#link(<{l}>)[{body}]");
                    } else {
                        out.push_str(&body);
                    }
                } else if let Some(target) = outside_target(href) {
                    // A link with no text shows its address.
                    let shown = if body.is_empty() {
                        format!("#{}", lit(&target))
                    } else {
                        body
                    };
                    let _ = write!(out, "#link({})[{shown}]", lit(&target));
                } else {
                    out.push_str(&body);
                }
            }
            Inline::Image {
                media,
                alt,
                width_pt,
                height_pt,
            } => {
                let Some((ext, width)) = self.picture(*media, *width_pt, *height_pt, space) else {
                    styled(alt, Style::empty(), out);
                    return;
                };
                let _ = write!(
                    out,
                    "#image(\"/media/{}.{ext}\", width: {width:.2}pt, alt: {})",
                    media.0,
                    lit(alt)
                );
            }
            Inline::Note(inner) => {
                if space.in_note {
                    // A note inside a note is written in brackets instead.
                    styled(&format!(" [{}]", plain_blocks(inner)), Style::empty(), out);
                } else {
                    out.push_str("#footnote[\n");
                    let inside = Space {
                        in_note: true,
                        ..space
                    };
                    self.blocks(inner, inside, out);
                    out.push(']');
                }
            }
            Inline::Anchor(name) => {
                let l = label(name);
                if self.used.insert(l.clone()) {
                    let _ = write!(out, "#metadata(none)<{l}>");
                }
            }
        }
    }

    /// The picture, when Typst can show it: a PNG, JPEG, GIF or WebP of at most
    /// [`MAX_PIXELS`] that decodes in full here. Typst therefore never sees a
    /// picture it cannot read. SVG and everything else is left out. Gives the
    /// extension of the file the layout is given and the width in points that
    /// it is shown at; the file is scaled to that width at [`PDF_PICTURE_DPI`]
    /// when it has more pixels than that.
    fn picture(
        &mut self,
        id: MediaId,
        width_pt: Option<f32>,
        height_pt: Option<f32>,
        space: Space,
    ) -> Option<(&'static str, f32)> {
        let head = match self.heads.get(&id) {
            Some(known) => *known,
            None => {
                let read = self.head(id);
                self.heads.insert(id, read);
                read
            }
        }?;
        let width = fit(head, width_pt, height_pt, space);
        // One picture may be shown at several sizes: the copy that the layout
        // gets is the one for the largest.
        let need = ((f64::from(width) * f64::from(PDF_PICTURE_DPI) / 72.0).ceil() as u64)
            .clamp(1, u64::from(head.width_px)) as u32;
        match self.kept.get(&id).copied() {
            Some(None) => None,
            Some(Some(kept)) => {
                if need > kept.width_px {
                    if let Some(bigger) = self.scale(id, head, need, Some(kept)) {
                        self.kept.insert(id, Some(bigger));
                        return Some((bigger.ext, width));
                    }
                }
                Some((kept.ext, width))
            }
            None => {
                self.dropped_for_budget = false;
                let kept = self.first_copy(id, head, need);
                if kept.is_none() && self.dropped_for_budget {
                    self.left_out += 1;
                }
                self.kept.insert(id, kept);
                kept.map(|k| (k.ext, width))
            }
        }
    }

    /// The header of the picture: its format and size, when it is one Typst
    /// takes and is no larger than [`MAX_PIXELS`].
    fn head(&self, id: MediaId) -> Option<Head> {
        let item = self.doc.media.get(id)?;
        if !matches!(
            item.mime.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        ) {
            return None;
        }
        let reader = image::ImageReader::new(Cursor::new(&item.bytes[..]))
            .with_guessed_format()
            .ok()?;
        let format = reader.format()?;
        if !matches!(
            format,
            image::ImageFormat::Png
                | image::ImageFormat::Jpeg
                | image::ImageFormat::Gif
                | image::ImageFormat::WebP
        ) {
            return None;
        }
        let (width_px, height_px) = reader.into_dimensions().ok()?;
        let area = u64::from(width_px) * u64::from(height_px);
        if width_px == 0 || height_px == 0 || area > MAX_PIXELS {
            return None;
        }
        Some(Head {
            width_px,
            height_px,
            format,
        })
    }

    /// The first copy of a picture that the layout is given, at most `need`
    /// pixels wide. `None` when it does not decode or the budgets are spent
    /// (which sets `dropped_for_budget`).
    fn first_copy(&mut self, id: MediaId, head: Head, need: u32) -> Option<Kept> {
        if need < head.width_px {
            return self.scale(id, head, need, None);
        }
        // The picture is no larger than it is shown: it goes in as it is, and
        // is decoded once to see that it reads.
        let item = self.doc.media.get(id)?;
        let area = u64::from(head.width_px) * u64::from(head.height_px);
        if self.stopped() {
            return None;
        }
        if !self.decode_budget(area) || !self.kept_budget(0, area) {
            self.dropped_for_budget = true;
            return None;
        }
        image::load_from_memory_with_format(&item.bytes, head.format).ok()?;
        self.kept_px += area;
        Some(Kept {
            ext: extension_for_mime(&item.mime),
            width_px: head.width_px,
            pixels: area,
        })
    }

    /// Scales the picture to `target` pixels wide and keeps the copy. `of` is
    /// the copy that this replaces: the new one has its extension, which the
    /// layout has already been told.
    fn scale(&mut self, id: MediaId, head: Head, target: u32, of: Option<Kept>) -> Option<Kept> {
        let item = self.doc.media.get(id)?;
        let height = (u64::from(head.height_px) * u64::from(target))
            .div_ceil(u64::from(head.width_px))
            .max(1);
        let area = u64::from(target) * height;
        let old = of.map_or(0, |k| k.pixels);
        if self.stopped() {
            return None;
        }
        let source = u64::from(head.width_px) * u64::from(head.height_px);
        if !self.decode_budget(source) || !self.kept_budget(old, area) {
            if of.is_none() {
                self.dropped_for_budget = true;
            }
            return None;
        }
        let img = image::load_from_memory_with_format(&item.bytes, head.format).ok()?;
        let small = img.resize_exact(target, height as u32, image::imageops::FilterType::Triangle);
        let mut out = Vec::new();
        let jpeg = of.map_or(head.format == image::ImageFormat::Jpeg, |k| k.ext == "jpg");
        let ext = if jpeg {
            small
                .to_rgb8()
                .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(
                    &mut out, 90,
                ))
                .ok()?;
            "jpg"
        } else {
            small
                .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
                .ok()?;
            "png"
        };
        self.scaled.insert(id.0, out);
        self.kept_px = self.kept_px.saturating_sub(old) + area;
        Some(Kept {
            ext,
            width_px: target,
            pixels: area,
        })
    }

    /// Whether the job was cancelled; once it was, no picture is decoded.
    fn stopped(&mut self) -> bool {
        self.cancelled = self.cancelled || (self.cancel)();
        self.cancelled
    }

    /// Takes `area` pixels of the decoding budget, when it holds them.
    fn decode_budget(&mut self, area: u64) -> bool {
        if self.decoded_px + area > self.caps.decoded_px {
            return false;
        }
        self.decoded_px += area;
        true
    }

    /// Whether the kept pictures may go from `old` to `new` pixels.
    fn kept_budget(&self, old: u64, new: u64) -> bool {
        self.kept_px.saturating_sub(old) + new <= self.caps.picture_px
    }
}

fn deeper(space: Space) -> Space {
    Space {
        depth: space.depth + 1,
        ..space
    }
}

/// `#set text(dir: rtl)` for text that starts in a right-to-left script.
fn direction(text: &str) -> &'static str {
    if starts_rtl(text) {
        "#set text(dir: rtl)\n"
    } else {
        ""
    }
}

/// The width in points that a picture is shown at: the size the source gave,
/// or its own, and never more than the space.
fn fit(pic: Head, width_pt: Option<f32>, height_pt: Option<f32>, space: Space) -> f32 {
    let good = |v: Option<f32>| v.filter(|v| v.is_finite() && *v > 0.0);
    let (pw, ph) = (pic.width_px as f32, pic.height_px as f32);
    let (w, h) = match (good(width_pt), good(height_pt)) {
        (Some(w), _) => (w, w * ph / pw),
        (None, Some(h)) => (h * pw / ph, h),
        (None, None) => (pw * PX_PT, ph * PX_PT),
    };
    let scale = (space.width / w).min(space.height / h).min(1.0);
    (w * scale).max(1.0)
}

/// Writes one text run with its styles.
fn styled(text: &str, style: Style, out: &mut String) {
    if text.is_empty() {
        return;
    }
    let mut s = if style.contains(Style::CODE) {
        format!("#raw({})", lit(text))
    } else {
        format!("#{}", lit(text))
    };
    for (flag, function) in [
        (Style::SMALLCAPS, "smallcaps"),
        (Style::SUB, "sub"),
        (Style::SUP, "super"),
        (Style::STRIKE, "strike"),
        (Style::UNDERLINE, "underline"),
        (Style::ITALIC, "emph"),
        (Style::BOLD, "strong"),
    ] {
        if style.contains(flag) {
            s = format!("#{function}[{s}]");
        }
    }
    out.push_str(&s);
}

/// The type size for a table of `columns` columns on one band, in points.
pub(super) fn table_size(columns: usize) -> f32 {
    let size = BODY_PT * (LANDSCAPE_COLUMNS as f32 / columns.max(1) as f32).min(1.0);
    size.max(MIN_TABLE_PT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Align;

    fn para(text: &str) -> Block {
        Block::Paragraph {
            content: vec![Inline::Text {
                text: text.to_string(),
                style: Style::empty(),
            }],
            align: Align::Left,
        }
    }

    fn caps() -> Caps {
        Caps {
            blocks: 10,
            text_bytes: 1000,
            picture_px: 1_000_000,
            decoded_px: 10_000_000,
        }
    }

    fn jpeg(w: u32, h: u32, shade: u8) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(w, h, image::Rgb([shade, 20, 30]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Jpeg)
            .unwrap();
        out
    }

    fn pictures(sizes: &[(u32, u32)]) -> Document {
        let mut doc = Document::default();
        let mut blocks = Vec::new();
        for (i, (w, h)) in sizes.iter().enumerate() {
            let media = doc
                .media
                .add("image/jpeg", jpeg(*w, *h, i as u8 * 40), "p.jpg");
            blocks.push(Block::Paragraph {
                content: vec![Inline::Image {
                    media,
                    alt: format!("alt{i}"),
                    width_pt: None,
                    height_pt: None,
                }],
                align: Align::Left,
            });
        }
        doc.blocks = blocks;
        doc
    }

    #[test]
    fn too_many_blocks_or_too_much_text_is_too_large() {
        let many = Document {
            blocks: (0..11).map(|_| para("x")).collect(),
            ..Default::default()
        };
        assert!(matches!(
            generate_with(&many, caps()),
            Err(Error::TooLarge(_))
        ));
        let long = Document {
            blocks: vec![para(&"x".repeat(1001))],
            ..Default::default()
        };
        assert!(matches!(
            generate_with(&long, caps()),
            Err(Error::TooLarge(_))
        ));
        let fine = Document {
            blocks: (0..10).map(|_| para("x")).collect(),
            ..Default::default()
        };
        assert!(generate_with(&fine, caps()).is_ok());
    }

    #[test]
    fn a_picture_larger_than_it_is_shown_is_scaled_to_300_dpi() {
        let doc = pictures(&[(5000, 100), (100, 100)]);
        let made = generate_with(&doc, caps()).unwrap();
        let wide = doc.media.items()[0].id.0;
        let small = doc.media.items()[1].id.0;
        let scaled = made.scaled.get(&wide).expect("the wide picture is scaled");
        let (w, h) = image::ImageReader::new(Cursor::new(&scaled[..]))
            .with_guessed_format()
            .unwrap()
            .into_dimensions()
            .unwrap();
        // It is shown as wide as the text area, which is under 500 pt.
        assert!((1000..=2100).contains(&w) && h >= 1, "{w}x{h}");
        let shown: f32 = made
            .source
            .split("#image(")
            .nth(1)
            .and_then(|s| s.split("width: ").nth(1))
            .and_then(|s| s.split("pt").next())
            .and_then(|s| s.parse().ok())
            .unwrap();
        assert_eq!(w, (shown * PDF_PICTURE_DPI / 72.0).ceil() as u32);
        assert!(!made.scaled.contains_key(&small));
        assert!(made.source.contains(&format!("/media/{wide}.jpg")));
    }

    #[test]
    fn pictures_past_the_pixel_budget_are_left_out_with_their_alt_text() {
        let doc = pictures(&[(100, 100), (100, 100), (100, 100)]);
        let tight = Caps {
            picture_px: 15_000,
            ..caps()
        };
        let made = generate_with(&doc, tight).unwrap();
        assert_eq!(made.source.matches("#image(").count(), 1, "{}", made.source);
        assert!(made.source.contains("alt1") && made.source.contains("alt2"));
        // Each picture left out is counted, for the job to say so.
        assert_eq!(made.left_out, 2);
        assert_eq!(generate_with(&doc, caps()).unwrap().left_out, 0);
        // Decoding is held to a budget too.
        let tight = Caps {
            decoded_px: 25_000,
            ..caps()
        };
        let made = generate_with(&doc, tight).unwrap();
        assert_eq!(made.source.matches("#image(").count(), 2);
        assert_eq!(made.left_out, 1);
    }

    /// `count` distinct JPEGs of a phone photo's size. They share one encoding
    /// and differ by a comment, so they cost nothing to make.
    fn phone_photos(count: usize) -> Document {
        let base = jpeg(4032, 3024, 7);
        let mut doc = Document::default();
        let mut blocks = Vec::new();
        for i in 0..count {
            let comment = format!("photo {i}");
            let mut bytes = base[..2].to_vec();
            bytes.extend_from_slice(&[0xFF, 0xFE]);
            bytes.extend_from_slice(&(comment.len() as u16 + 2).to_be_bytes());
            bytes.extend_from_slice(comment.as_bytes());
            bytes.extend_from_slice(&base[2..]);
            let media = doc.media.add("image/jpeg", bytes, "p.jpg");
            blocks.push(Block::Paragraph {
                content: vec![Inline::Image {
                    media,
                    alt: format!("alt{i}"),
                    width_pt: None,
                    height_pt: None,
                }],
                align: Align::Left,
            });
        }
        doc.blocks = blocks;
        doc
    }

    #[test]
    fn forty_phone_photos_are_all_kept() {
        let doc = phone_photos(40);
        assert_eq!(doc.media.items().len(), 40);
        let made = generate(&doc, &|| false).unwrap();
        assert_eq!(made.source.matches("#image(").count(), 40);
        assert_eq!(made.left_out, 0);
        assert_eq!(made.scaled.len(), 40);
    }

    #[test]
    fn a_picture_shown_at_two_sizes_is_kept_for_the_larger() {
        let mut doc = pictures(&[(1500, 1000)]);
        let media = doc.media.items()[0].id;
        let image = |width_pt| Inline::Image {
            media,
            alt: "a".into(),
            width_pt: Some(width_pt),
            height_pt: None,
        };
        doc.blocks = vec![Block::Paragraph {
            content: vec![image(72.0), image(288.0)],
            align: Align::Left,
        }];
        let made = generate_with(&doc, caps()).unwrap();
        let kept = made.scaled.get(&media.0).unwrap();
        let (w, _) = image::ImageReader::new(Cursor::new(&kept[..]))
            .with_guessed_format()
            .unwrap()
            .into_dimensions()
            .unwrap();
        assert_eq!(w, 1200);
        assert_eq!(
            made.source
                .matches(&format!("/media/{}.jpg", media.0))
                .count(),
            2
        );
        assert_eq!(made.left_out, 0);
    }
}
