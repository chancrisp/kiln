//! The document model that every reader produces and every writer consumes.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::{BitOr, BitOrAssign};

/// A whole document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Document {
    /// Title, authors, language and date.
    pub meta: Meta,
    /// The body, in reading order.
    pub blocks: Vec<Block>,
    /// The pictures that the body refers to.
    pub media: Media,
    /// The page size and margins, when the source gave them.
    pub page: Option<PageSetup>,
    /// The header and footer repeated on every page, when the source had them.
    pub running: Option<Box<Running>>,
}

/// A running header and footer: the lines at the top and at the bottom of
/// every page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Running {
    /// The header's lines, top to bottom.
    pub header: Vec<RunningLine>,
    /// The footer's lines, top to bottom.
    pub footer: Vec<RunningLine>,
    /// How far the header's top is from the top of the page, in points.
    pub header_pt: f32,
    /// How far the footer's bottom is from the bottom of the page, in points.
    pub footer_pt: f32,
    /// Whether the first page has no header or footer, as a title page.
    pub first_page_plain: bool,
    /// The number the first page has: 1, or 0 where a title page is not
    /// counted.
    pub first_number: u32,
}

/// One line of a header or footer: what is at its left, its middle and its
/// right, in one look.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunningLine {
    pub left: Vec<RunningBit>,
    pub center: Vec<RunningBit>,
    pub right: Vec<RunningBit>,
    /// Bold, italic and the rest.
    pub style: Style,
    pub look: Option<RunLook>,
}

/// A piece of a header or footer line.
#[derive(Debug, Clone, PartialEq)]
pub enum RunningBit {
    Text(String),
    /// The number of the page it is on.
    PageNumber,
}

/// The facts about a document that are not part of its body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Meta {
    /// The title.
    pub title: Option<String>,
    /// Whether `title` is only a stand-in, such as the file's name, that the
    /// source never gave. A stand-in goes into the file's metadata (an EPUB's
    /// `dc:title`, a PDF's document info, an HTML `<title>`) and is never
    /// shown as text, a heading or a Markdown front-matter title.
    pub title_is_fallback: bool,
    /// The authors, in order.
    pub authors: Vec<String>,
    /// The language tag, such as `en-GB`.
    pub language: Option<String>,
    /// The date as the source wrote it.
    pub date: Option<String>,
}

/// Page size and margins in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageSetup {
    /// Page width.
    pub width_pt: f32,
    /// Page height.
    pub height_pt: f32,
    /// Margins in the order top, right, bottom, left.
    pub margins_pt: [f32; 4],
}

/// Horizontal alignment of a paragraph or a cell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Align {
    /// Flush left, or the source's default.
    #[default]
    Left,
    /// Centred.
    Center,
    /// Flush right.
    Right,
    /// Justified.
    Justify,
}

/// How an ordered list counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NumStyle {
    /// 1, 2, 3.
    #[default]
    Decimal,
    /// a, b, c.
    LowerAlpha,
    /// A, B, C.
    UpperAlpha,
    /// i, ii, iii.
    LowerRoman,
    /// I, II, III.
    UpperRoman,
}

/// The numbering of an ordered list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ordered {
    /// The number of the first item.
    pub start: u32,
    /// How the numbers are written.
    pub style: NumStyle,
}

impl Default for Ordered {
    fn default() -> Self {
        Ordered {
            start: 1,
            style: NumStyle::Decimal,
        }
    }
}

/// A block of a document.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// A heading.
    Heading {
        /// The level, 1 to 6.
        level: u8,
        /// The heading's text.
        content: Vec<Inline>,
        /// The anchor name that links point to.
        id: Option<String>,
    },
    /// A paragraph.
    Paragraph {
        /// The paragraph's text.
        content: Vec<Inline>,
        /// The alignment.
        align: Align,
    },
    /// A bulleted or numbered list.
    List {
        /// The numbering, or `None` for bullets.
        ordered: Option<Ordered>,
        /// The items, each a run of blocks.
        items: Vec<Vec<Block>>,
    },
    /// A table.
    Table(Table),
    /// A quotation.
    Quote(Vec<Block>),
    /// A block of code.
    Code {
        /// The code as written.
        text: String,
        /// The language name, when the source gave one.
        lang: Option<String>,
    },
    /// A horizontal rule.
    Rule,
    /// A page break.
    PageBreak,
    /// A block with the look its source gave it. Only a source that says how
    /// its text is laid out (a PDF) makes one; a writer that has no use for
    /// the look writes the block inside as it is.
    Styled {
        /// The look.
        look: Box<BlockLook>,
        /// The paragraph, heading, list or table it applies to.
        block: Box<Block>,
    },
}

impl Block {
    /// The block inside any [`Block::Styled`] look.
    pub fn plain(&self) -> &Block {
        let mut b = self;
        while let Block::Styled { block, .. } = b {
            b = block;
        }
        b
    }

    /// The block inside any [`Block::Styled`] look.
    pub fn plain_mut(&mut self) -> &mut Block {
        let mut b = self;
        while let Block::Styled { block, .. } = b {
            b = &mut **block;
        }
        b
    }

    /// The look of a [`Block::Styled`], or `None`.
    pub fn look(&self) -> Option<&BlockLook> {
        match self {
            Block::Styled { look, .. } => Some(look),
            _ => None,
        }
    }
}

/// A colour as red, green and blue.
pub type Rgb = [u8; 3];

/// A line drawn along a side of a paragraph or a cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Border {
    /// How thick it is, in points.
    pub width_pt: f32,
    /// Its colour.
    pub color: Rgb,
    /// How far it is from the text, in points.
    pub space_pt: f32,
}

/// A tab stop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TabStop {
    /// Where it is, in points from the left of the text.
    pub pos_pt: f32,
    /// How the text after the tab lines up on it: left, centre or right.
    pub align: Align,
    /// What is drawn along the space the tab takes.
    pub leader: TabLeader,
}

/// What a tab draws along the space it takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TabLeader {
    /// Nothing.
    #[default]
    None,
    /// A line.
    Line,
    /// Dots, as a table of contents draws between a title and its page.
    Dots,
    /// A line halfway up the text, as beside a heading. The tab's own text
    /// is struck through, which draws it in Word; a format whose readers do
    /// not strike through a tab draws a leader of dashes.
    Middle,
}

/// How a paragraph, heading, list or table looks, when the source said.
/// Every part that is `None` (or empty, or false) is left to the writer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlockLook {
    /// Set in the Title style rather than as a heading or plain paragraph.
    pub title: bool,
    /// The alignment, for a block that has none of its own (a heading).
    pub align: Option<Align>,
    /// Space above, in points.
    pub space_before_pt: Option<f32>,
    /// Space below, in points.
    pub space_after_pt: Option<f32>,
    /// The distance from one baseline to the next, in points.
    pub line_pt: Option<f32>,
    /// The line spacing as a multiple of the lines' own height, when
    /// `line_pt` is not given: 1 for single, which suits a line that holds
    /// a picture.
    pub line_times: Option<f32>,
    /// Indent from the left of the text, in points.
    pub indent_left_pt: Option<f32>,
    /// Indent from the right of the text, in points.
    pub indent_right_pt: Option<f32>,
    /// How much further in the first line starts, in points; less than zero
    /// for a hanging first line.
    pub first_line_pt: Option<f32>,
    /// Tab stops.
    pub tabs: Vec<TabStop>,
    /// Starts on a new page.
    pub page_break_before: bool,
    /// Starts the next column of a part of a page set in columns.
    pub column_break_before: bool,
    /// A line above.
    pub border_top: Option<Border>,
    /// A line below.
    pub border_bottom: Option<Border>,
    /// The colour behind it.
    pub shade: Option<Rgb>,
    /// The character a bulleted list item's bullet is, for the list it starts.
    pub bullet: Option<char>,
    /// Starts a part of the page set in this many columns, with this gap in
    /// points between them; the part goes on until the next block that says.
    pub columns: Option<(u8, f32)>,
}

/// How a table looks, when the source said.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableLook {
    /// The width of the whole table, in points.
    pub width_pt: Option<f32>,
    /// How far in from the left of the text it starts, in points.
    pub indent_pt: Option<f32>,
    /// The space between a cell's sides and its text, in points.
    pub cell_pad_pt: Option<f32>,
    /// The look of each cell, row by row, in the same shape as the rows.
    pub cells: Vec<Vec<CellLook>>,
    /// The least height of each row, in points.
    pub row_heights_pt: Vec<f32>,
}

/// How a table cell looks.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CellLook {
    /// The lines along its top, bottom, left and right; `None` for none.
    pub top: Option<Border>,
    /// The line along its bottom.
    pub bottom: Option<Border>,
    /// The line along its left.
    pub left: Option<Border>,
    /// The line along its right.
    pub right: Option<Border>,
    /// The colour behind it.
    pub shade: Option<Rgb>,
}

/// How a run of text looks, when the source said.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunLook {
    /// The font family, such as `Times New Roman`.
    pub font: Option<String>,
    /// Whether the font is one of fixed-width characters, serif or neither,
    /// for a reader that has to pick another font.
    pub family: FontKind,
    /// The size in points.
    pub size_pt: Option<f32>,
    /// The colour of the text.
    pub color: Option<Rgb>,
    /// The colour behind the text.
    pub shade: Option<Rgb>,
    /// Room added after each character, in points; less than none sets the
    /// characters closer.
    pub spacing_pt: Option<f32>,
}

/// The kind of a font, for choosing another one when it is missing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FontKind {
    /// Not known.
    #[default]
    Unknown,
    /// A serif font.
    Serif,
    /// A sans-serif font.
    Sans,
    /// Every character the same width.
    Mono,
}

/// A table.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Table {
    /// The caption.
    pub caption: Vec<Inline>,
    /// How many rows at the top are headings.
    pub head_rows: usize,
    /// The rows of cells.
    pub rows: Vec<Vec<Cell>>,
    /// Column widths as fractions of the table, or empty.
    pub widths: Vec<f32>,
    /// The borders and shading the source gave, or `None`.
    pub look: Option<Box<TableLook>>,
}

/// A table cell.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    /// The cell's content.
    pub blocks: Vec<Block>,
    /// Columns the cell covers.
    pub col_span: u32,
    /// Rows the cell covers.
    pub row_span: u32,
    /// The alignment.
    pub align: Align,
}

impl Default for Cell {
    fn default() -> Self {
        Cell {
            blocks: Vec::new(),
            col_span: 1,
            row_span: 1,
            align: Align::Left,
        }
    }
}

/// A piece of text or another item inside a paragraph.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    /// A run of text with one style.
    Text {
        /// The text.
        text: String,
        /// The style.
        style: Style,
    },
    /// A link.
    Link {
        /// The target: http(s), mailto, or `#anchor`.
        href: String,
        /// The text that carries the link.
        content: Vec<Inline>,
    },
    /// A picture from the document's media.
    Image {
        /// The picture.
        media: MediaId,
        /// The alternative text.
        alt: String,
        /// The width in points, when the source gave one.
        width_pt: Option<f32>,
        /// The height in points, when the source gave one.
        height_pt: Option<f32>,
    },
    /// A line break.
    Break,
    /// A footnote or endnote.
    Note(Vec<Block>),
    /// A place that a link can point to.
    Anchor(String),
    /// Text with the look its source gave it: the font, size and colour.
    /// Only a source that says how its text looks (a PDF) makes one; a
    /// writer that has no use for the look writes the content as it is.
    Span {
        /// The look.
        look: Box<RunLook>,
        /// The text it applies to.
        content: Vec<Inline>,
    },
    /// Something set at one place on the page, out of the run of the text,
    /// on the page where the paragraph holding it is. Only a source that
    /// says where things are on its pages (a PDF) makes one; a writer that
    /// can't place it writes what it holds where it is.
    Float(Box<Float>),
}

/// Something set at one place on the page: a picture behind the text, a
/// stamp drawn across it, or a block of text or a line on a page whose
/// layout the run of the text can't follow.
#[derive(Debug, Clone, PartialEq)]
pub struct Float {
    /// Its left and top, from the left and top of the page, in points.
    pub x_pt: f32,
    pub y_pt: f32,
    /// Its width and height, in points.
    pub width_pt: f32,
    pub height_pt: f32,
    /// How far it is turned clockwise about its middle, in degrees.
    pub turn_deg: f32,
    /// Drawn behind the text, not in front of it.
    pub behind: bool,
    /// Drawn at this place on page after page, as a letterhead is: a writer
    /// that can't place it leaves it out.
    pub repeats: bool,
    /// What it is.
    pub content: FloatContent,
}

impl Float {
    /// What a writer that can't place it writes where it is: its picture,
    /// unless it is behind the text, and its paragraphs, a line each.
    pub fn as_inlines(&self) -> Vec<Inline> {
        match &self.content {
            FloatContent::Picture { media, alt } if !self.behind && !self.repeats => {
                vec![Inline::Image {
                    media: *media,
                    alt: alt.clone(),
                    width_pt: Some(self.width_pt),
                    height_pt: Some(self.height_pt),
                }]
            }
            FloatContent::Picture { .. } | FloatContent::Line { .. } => Vec::new(),
            FloatContent::Text(blocks) => {
                let mut out = Vec::new();
                for block in blocks {
                    if !out.is_empty() {
                        out.push(Inline::Break);
                    }
                    match block.plain() {
                        Block::Paragraph { content, .. } | Block::Heading { content, .. } => {
                            out.extend(content.iter().cloned());
                        }
                        other => out.push(Inline::Text {
                            text: crate::write::plain_blocks(std::slice::from_ref(other)),
                            style: Style::empty(),
                        }),
                    }
                }
                out
            }
        }
    }
}

/// `doc` with each [`Float`] made what it holds, where it is, for a writer
/// that can't place one; `None` when it has none.
pub fn without_floats(doc: &Document) -> Option<Document> {
    fn has(blocks: &[Block]) -> bool {
        let mut blocks: Vec<&Block> = blocks.iter().collect();
        let mut inlines: Vec<&Inline> = Vec::new();
        while let Some(b) = blocks.pop() {
            match b {
                Block::Heading { content, .. } | Block::Paragraph { content, .. } => {
                    inlines.extend(content)
                }
                Block::List { items, .. } => blocks.extend(items.iter().flatten()),
                Block::Table(t) => {
                    inlines.extend(&t.caption);
                    blocks.extend(t.rows.iter().flatten().flat_map(|c| &c.blocks));
                }
                Block::Quote(inner) => blocks.extend(inner),
                Block::Styled { block, .. } => blocks.push(block),
                Block::Code { .. } | Block::Rule | Block::PageBreak => {}
            }
            while let Some(i) = inlines.pop() {
                match i {
                    Inline::Float(_) => return true,
                    Inline::Link { content, .. } | Inline::Span { content, .. } => {
                        inlines.extend(content)
                    }
                    Inline::Note(inner) => blocks.extend(inner),
                    _ => {}
                }
            }
        }
        false
    }
    fn fix_blocks(blocks: &mut [Block]) {
        for b in blocks {
            match b {
                Block::Heading { content, .. } | Block::Paragraph { content, .. } => {
                    fix_inlines(content)
                }
                Block::List { items, .. } => items.iter_mut().for_each(|i| fix_blocks(i)),
                Block::Table(t) => {
                    fix_inlines(&mut t.caption);
                    for c in t.rows.iter_mut().flatten() {
                        fix_blocks(&mut c.blocks);
                    }
                }
                Block::Quote(inner) => fix_blocks(inner),
                Block::Styled { block, .. } => fix_blocks(std::slice::from_mut(&mut **block)),
                Block::Code { .. } | Block::Rule | Block::PageBreak => {}
            }
        }
    }
    fn fix_inlines(inlines: &mut Vec<Inline>) {
        // What one float holds stands on lines of its own, apart from the
        // text and the floats around it.
        let mut after_float = false;
        for i in std::mem::take(inlines) {
            if let Inline::Float(f) = &i {
                let shown = f.as_inlines();
                if !shown.is_empty() {
                    if !inlines.is_empty() {
                        inlines.push(Inline::Break);
                    }
                    inlines.extend(shown);
                    after_float = true;
                }
                continue;
            }
            if std::mem::take(&mut after_float) {
                inlines.push(Inline::Break);
            }
            match i {
                Inline::Float(_) => {}
                Inline::Link { href, mut content } => {
                    fix_inlines(&mut content);
                    inlines.push(Inline::Link { href, content });
                }
                Inline::Span { look, mut content } => {
                    fix_inlines(&mut content);
                    inlines.push(Inline::Span { look, content });
                }
                Inline::Note(mut inner) => {
                    fix_blocks(&mut inner);
                    inlines.push(Inline::Note(inner));
                }
                other => inlines.push(other),
            }
        }
    }
    if !has(&doc.blocks) {
        return None;
    }
    let mut doc = doc.clone();
    fix_blocks(&mut doc.blocks);
    Some(doc)
}

/// What a [`Float`] holds.
#[derive(Debug, Clone, PartialEq)]
pub enum FloatContent {
    /// A picture from the document's media, filling it.
    Picture {
        /// The picture.
        media: MediaId,
        /// The alternative text.
        alt: String,
    },
    /// Paragraphs, set in it from its top.
    Text(Vec<Block>),
    /// A straight line from its top left to its bottom right: across it
    /// when it has no height, down it when it has no width.
    Line {
        /// Its colour.
        color: Rgb,
        /// How thick it is, in points.
        width_pt: f32,
    },
}

/// The styles of a text run, as a bit set.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Style(u16);

impl Style {
    /// Bold.
    pub const BOLD: Style = Style(1);
    /// Italic.
    pub const ITALIC: Style = Style(1 << 1);
    /// Underlined.
    pub const UNDERLINE: Style = Style(1 << 2);
    /// Struck through.
    pub const STRIKE: Style = Style(1 << 3);
    /// Superscript.
    pub const SUP: Style = Style(1 << 4);
    /// Subscript.
    pub const SUB: Style = Style(1 << 5);
    /// Code.
    pub const CODE: Style = Style(1 << 6);
    /// Small capitals.
    pub const SMALLCAPS: Style = Style(1 << 7);

    /// No style.
    pub const fn empty() -> Style {
        Style(0)
    }

    /// The raw bits.
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Whether no style is set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether every style in `other` is set.
    pub const fn contains(self, other: Style) -> bool {
        self.0 & other.0 == other.0
    }

    /// Sets every style in `other`.
    pub fn insert(&mut self, other: Style) {
        self.0 |= other.0;
    }

    /// Clears every style in `other`.
    pub fn remove(&mut self, other: Style) {
        self.0 &= !other.0;
    }
}

impl BitOr for Style {
    type Output = Style;
    fn bitor(self, rhs: Style) -> Style {
        Style(self.0 | rhs.0)
    }
}

impl BitOrAssign for Style {
    fn bitor_assign(&mut self, rhs: Style) {
        self.0 |= rhs.0;
    }
}

/// The identity of a picture in a document's [`Media`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MediaId(pub u32);

/// One stored picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaItem {
    /// The picture's identity.
    pub id: MediaId,
    /// The MIME type, such as `image/png`.
    pub mime: String,
    /// The file's bytes.
    pub bytes: Vec<u8>,
    /// The file name the source used, or one Kiln made.
    pub name: String,
}

/// The pictures of a document. Two pictures with the same bytes and MIME
/// type are stored once.
#[derive(Debug, Clone, Default)]
pub struct Media {
    items: Vec<MediaItem>,
    by_hash: HashMap<u64, Vec<u32>>,
}

impl Media {
    /// Stores a picture and returns its id. A picture already stored with the
    /// same MIME type and bytes gives the id it has.
    pub fn add(&mut self, mime: &str, bytes: Vec<u8>, name: &str) -> MediaId {
        let mut hasher = DefaultHasher::new();
        mime.hash(&mut hasher);
        bytes.hash(&mut hasher);
        let key = hasher.finish();
        if let Some(ids) = self.by_hash.get(&key) {
            for &i in ids {
                let item = &self.items[i as usize];
                if item.mime == mime && item.bytes == bytes {
                    return item.id;
                }
            }
        }
        let index = self.items.len() as u32;
        let id = MediaId(index);
        self.items.push(MediaItem {
            id,
            mime: mime.to_string(),
            bytes,
            name: name.to_string(),
        });
        self.by_hash.entry(key).or_default().push(index);
        id
    }

    /// The picture with this id.
    pub fn get(&self, id: MediaId) -> Option<&MediaItem> {
        self.items.get(id.0 as usize)
    }

    /// Every stored picture, in the order they were added.
    pub fn items(&self) -> &[MediaItem] {
        &self.items
    }

    /// The total size of the stored pictures, in bytes.
    pub fn total_bytes(&self) -> u64 {
        self.items.iter().map(|i| i.bytes.len() as u64).sum()
    }
}

impl PartialEq for Media {
    fn eq(&self, other: &Self) -> bool {
        self.items == other.items
    }
}
