//! The body of an ODT file: blocks, inlines, lists, tables, notes and
//! pictures, with the automatic styles that they ask for.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Cursor;

use image::ImageReader;

use super::super::docx::{layout, Placed};
use super::super::plain_blocks;
use super::{pt, NS, XML_HEAD};
use crate::model::{
    Align, Block, BlockLook, Border, Cell, CellLook, Float, FloatContent, FontKind, Inline, Media,
    MediaId, NumStyle, Ordered, PageSetup, Rgb, RunLook, Style, Table,
};
use crate::read::clean_href;
use crate::xml::{escape, escape_attr};

/// Where a block is being written: the named style that its paragraphs take,
/// and the alignment that a paragraph without its own takes from its cell.
#[derive(Clone, Copy)]
struct Ctx {
    base: &'static str,
    align: Align,
}

const BODY: Ctx = Ctx {
    base: "Text_20_body",
    align: Align::Left,
};

/// The most list levels that a list style defines.
const LIST_LEVELS: u32 = 10;

/// The most automatic styles of one kind that a document makes; past it,
/// the named style is used as it is.
const MAX_STYLES: usize = 4096;

/// The most columns a section of the page has.
const MAX_COLUMNS: u8 = 6;

/// The named heading styles, by level.
const HEADINGS: [&str; 6] = [
    "Heading_20_1",
    "Heading_20_2",
    "Heading_20_3",
    "Heading_20_4",
    "Heading_20_5",
    "Heading_20_6",
];

fn hex(c: Rgb) -> String {
    format!("{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn border(b: Option<Border>) -> String {
    match b {
        Some(b) => format!(
            "{} solid #{}",
            pt(b.width_pt.clamp(0.25, 6.0)),
            hex(b.color)
        ),
        None => "none".to_owned(),
    }
}

/// Whether inlines are a row of underscores and nothing else, as a line
/// drawn with them under the heads of a table.
fn underscores(content: &[Inline]) -> bool {
    let mut n = 0usize;
    let mut only = true;
    fn walk(content: &[Inline], n: &mut usize, only: &mut bool, depth: usize) {
        for i in content {
            match i {
                Inline::Text { text, .. } => {
                    for c in text.chars() {
                        match c {
                            '_' => *n += 1,
                            ' ' => {}
                            _ => *only = false,
                        }
                    }
                }
                Inline::Span { content, .. } if depth < 8 => walk(content, n, only, depth + 1),
                _ => *only = false,
            }
            if !*only {
                return;
            }
        }
    }
    walk(content, &mut n, &mut only, 0);
    only && n >= 8
}

/// The paragraph properties a look gives: attributes, then `|`, then the
/// elements inside the properties.
fn para_props(l: &BlockLook) -> String {
    let mut a = String::new();
    let len = |v: f32| pt(v.clamp(-1584.0, 1584.0));
    if let Some(v) = l.space_before_pt {
        let _ = write!(a, " fo:margin-top=\"{}\"", len(v.max(0.0)));
    }
    if let Some(v) = l.space_after_pt {
        let _ = write!(a, " fo:margin-bottom=\"{}\"", len(v.max(0.0)));
    }
    if let Some(v) = l.line_times {
        let _ = write!(
            a,
            " fo:line-height=\"{}%\"",
            (v * 100.0).round().clamp(10.0, 1000.0)
        );
    } else if let Some(v) = l.line_pt {
        let _ = write!(a, " fo:line-height=\"{}\"", len(v.max(0.5)));
    }
    if let Some(v) = l.indent_left_pt {
        let _ = write!(a, " fo:margin-left=\"{}\"", len(v));
    }
    if let Some(v) = l.indent_right_pt {
        let _ = write!(a, " fo:margin-right=\"{}\"", len(v));
    }
    if let Some(v) = l.first_line_pt {
        let _ = write!(a, " fo:text-indent=\"{}\"", len(v));
    }
    if l.page_break_before {
        a.push_str(" fo:break-before=\"page\"");
    } else if l.column_break_before {
        a.push_str(" fo:break-before=\"column\"");
    }
    if l.border_top.is_some() || l.border_bottom.is_some() {
        let _ = write!(
            a,
            " fo:border-top=\"{}\" fo:border-bottom=\"{}\" fo:border-left=\"none\" fo:border-right=\"none\"",
            border(l.border_top),
            border(l.border_bottom)
        );
        if let Some(b) = l.border_bottom {
            let _ = write!(a, " fo:padding-bottom=\"{}\"", len(b.space_pt.max(0.0)));
        }
        if let Some(b) = l.border_top {
            let _ = write!(a, " fo:padding-top=\"{}\"", len(b.space_pt.max(0.0)));
        }
    }
    if let Some(c) = l.shade {
        let _ = write!(a, " fo:background-color=\"#{}\"", hex(c));
    }
    if a.is_empty() && l.tabs.is_empty() {
        return String::new();
    }
    let mut children = String::new();
    if !l.tabs.is_empty() {
        // A tab stop's place in ODF is from the paragraph's left indent, and
        // in the model from the left of the text, as in Word.
        let indent = l.indent_left_pt.unwrap_or(0.0).clamp(-1584.0, 1584.0);
        children.push_str("<style:tab-stops>");
        for t in l.tabs.iter().take(32) {
            let kind = match t.align {
                Align::Center => "center",
                Align::Right => "right",
                _ => "left",
            };
            let _ = write!(
                children,
                "<style:tab-stop style:position=\"{}\" style:type=\"{kind}\"",
                len(t.pos_pt.max(0.0) - indent)
            );
            match t.leader {
                crate::model::TabLeader::None => {}
                crate::model::TabLeader::Line => {
                    children.push_str(" style:leader-style=\"solid\" style:leader-text=\"_\"")
                }
                crate::model::TabLeader::Dots => {
                    children.push_str(" style:leader-style=\"dotted\" style:leader-text=\".\"")
                }
                crate::model::TabLeader::Middle => children
                    .push_str(" style:leader-style=\"solid\" style:leader-text=\"\u{2014}\""),
            }
            children.push_str("/>");
        }
        children.push_str("</style:tab-stops>");
    }
    format!("{a}|{children}")
}

/// The text properties a run's look gives.
pub(super) fn run_props(l: &RunLook) -> String {
    let mut a = String::new();
    if let Some(f) = &l.font {
        let generic = match l.family {
            FontKind::Serif => " style:font-family-generic=\"roman\"",
            FontKind::Sans => " style:font-family-generic=\"swiss\"",
            FontKind::Mono => " style:font-family-generic=\"modern\" style:font-pitch=\"fixed\"",
            FontKind::Unknown => "",
        };
        // The name is quoted with apostrophes, so it can't hold one.
        let name: String = f.chars().filter(|c| *c != '\'').collect();
        let _ = write!(a, " fo:font-family=\"'{}'\"{generic}", escape_attr(&name));
    }
    if let Some(s) = l.size_pt.filter(|s| s.is_finite() && *s > 0.0) {
        let _ = write!(a, " fo:font-size=\"{}\"", pt(s.min(1638.0)));
    }
    if let Some(c) = l.color {
        let _ = write!(a, " fo:color=\"#{}\"", hex(c));
    }
    if let Some(c) = l.shade {
        let _ = write!(a, " fo:background-color=\"#{}\"", hex(c));
    }
    if let Some(sp) = l.spacing_pt.filter(|s| s.is_finite()) {
        let _ = write!(a, " fo:letter-spacing=\"{}\"", pt(sp.clamp(-100.0, 100.0)));
    }
    a
}

pub(super) struct Body<'a> {
    media: &'a Media,
    page: PageSetup,
    /// The paragraph styles made for an alignment and a look: `P1`, `P2`,
    /// and so on. The look is the paragraph properties it adds.
    para_styles: Vec<(&'static str, Align, String)>,
    /// Where each of `para_styles` is.
    para_index: HashMap<(&'static str, Align, String), usize>,
    /// The text styles made for a set of marks and a look: `T1`, `T2`, and
    /// so on.
    text_styles: Vec<(Style, Option<RunLook>)>,
    /// Where each of `text_styles` is, by its marks and its look's properties.
    text_index: HashMap<(Style, Option<String>), usize>,
    /// The look of the text being written, inside a span.
    run_look: Option<RunLook>,
    /// The cell styles made for a cell's lines and shade: `C1`, `C2`, ...
    cell_styles: Vec<String>,
    /// The row styles made for a row's least height: `R1`, `R2`, ...
    row_styles: Vec<u32>,
    /// Each table's left indent and whether it has its own width.
    table_place: Vec<Option<f32>>,
    /// The sections of columns: their count and gap, `Sect1`, `Sect2`, ...
    sections: Vec<(u8, f32)>,
    /// Whether a section of columns is open.
    in_section: bool,
    /// The list styles: `L1`, `L2`, and so on.
    /// Each list's numbering, and where its items' text starts when they
    /// say.
    lists: Vec<(Option<Ordered>, Option<f32>)>,
    /// The column widths of each table, in points: `Tbl1`, `Tbl2`, and so on.
    tables: Vec<Vec<f32>>,
    notes: usize,
    in_note: bool,
    /// The pictures to write: file name, MIME type and bytes.
    pub(super) images: Vec<(String, &'static str, Vec<u8>)>,
    image_files: HashMap<MediaId, Option<usize>>,
    frames: usize,
    /// The graphic styles of floats: `fl1`, `fl2`, and so on.
    float_styles: Vec<String>,
    float_index: HashMap<String, usize>,
    /// Whether a float's text is being written, inside which another float
    /// is written where it is.
    in_float: bool,
}

fn jc(align: Align) -> Option<&'static str> {
    match align {
        Align::Left => None,
        Align::Center => Some("center"),
        Align::Right => Some("end"),
        Align::Justify => Some("justify"),
    }
}

fn num_format(style: NumStyle) -> &'static str {
    match style {
        NumStyle::Decimal => "1",
        NumStyle::LowerAlpha => "a",
        NumStyle::UpperAlpha => "A",
        NumStyle::LowerRoman => "i",
        NumStyle::UpperRoman => "I",
    }
}

impl<'a> Body<'a> {
    pub(super) fn new(media: &'a Media, page: PageSetup) -> Self {
        Body {
            media,
            page,
            para_styles: Vec::new(),
            para_index: HashMap::new(),
            text_styles: Vec::new(),
            text_index: HashMap::new(),
            run_look: None,
            cell_styles: Vec::new(),
            row_styles: Vec::new(),
            table_place: Vec::new(),
            sections: Vec::new(),
            in_section: false,
            lists: Vec::new(),
            tables: Vec::new(),
            notes: 0,
            in_note: false,
            images: Vec::new(),
            image_files: HashMap::new(),
            frames: 0,
            float_styles: Vec::new(),
            float_index: HashMap::new(),
            in_float: false,
        }
    }

    fn text_width(&self) -> f32 {
        (self.page.width_pt - self.page.margins_pt[1] - self.page.margins_pt[3]).max(36.0)
    }

    /// The `content.xml` part, around the already written body text.
    pub(super) fn content_xml(&self, body: &str) -> String {
        let mut out = format!(
            "{XML_HEAD}<office:document-content {NS} office:version=\"1.3\"><office:automatic-styles>"
        );
        for (i, (base, align, look)) in self.para_styles.iter().enumerate() {
            let (attrs, children) = look.split_once('|').unwrap_or((look.as_str(), ""));
            let _ = write!(
                out,
                "<style:style style:name=\"P{}\" style:family=\"paragraph\" \
                 style:parent-style-name=\"{base}\"><style:paragraph-properties fo:text-align=\"{}\"{attrs}",
                i + 1,
                jc(*align).unwrap_or("start")
            );
            if children.is_empty() {
                out.push_str("/></style:style>");
            } else {
                let _ = write!(
                    out,
                    ">{children}</style:paragraph-properties></style:style>"
                );
            }
        }
        for (i, (style, look)) in self.text_styles.iter().enumerate() {
            let _ = write!(
                out,
                "<style:style style:name=\"T{}\" style:family=\"text\"><style:text-properties",
                i + 1
            );
            if let Some(l) = look {
                out.push_str(&run_props(l));
            }
            // Inside a span, the text is bold or italic only where it says.
            if style.contains(Style::BOLD) {
                out.push_str(" fo:font-weight=\"bold\"");
            } else if look.is_some() {
                out.push_str(" fo:font-weight=\"normal\"");
            }
            if style.contains(Style::ITALIC) {
                out.push_str(" fo:font-style=\"italic\"");
            } else if look.is_some() {
                out.push_str(" fo:font-style=\"normal\"");
            }
            if style.contains(Style::UNDERLINE) {
                out.push_str(
                    " style:text-underline-style=\"solid\" style:text-underline-width=\"auto\" \
                     style:text-underline-color=\"font-color\"",
                );
            }
            if style.contains(Style::STRIKE) {
                out.push_str(" style:text-line-through-style=\"solid\"");
            }
            if style.contains(Style::SUP) {
                out.push_str(" style:text-position=\"super 58%\"");
            } else if style.contains(Style::SUB) {
                out.push_str(" style:text-position=\"sub 58%\"");
            }
            if style.contains(Style::SMALLCAPS) {
                out.push_str(" fo:font-variant=\"small-caps\"");
            }
            if style.contains(Style::CODE) {
                out.push_str(
                    " fo:font-family=\"'Courier New'\" style:font-family-generic=\"modern\"",
                );
            }
            out.push_str("/></style:style>");
        }
        for (i, (ordered, text_at)) in self.lists.iter().enumerate() {
            let _ = write!(out, "<text:list-style style:name=\"L{}\">", i + 1);
            for level in 1..=LIST_LEVELS {
                // Items that say where their text starts have the tab after
                // the label there, so the text starts where they say.
                let indent = match text_at {
                    Some(v) => pt(v.clamp(0.0, 1584.0)),
                    None => format!("{}pt", 36 * level),
                };
                let props = format!(
                    "<style:list-level-properties text:list-level-position-and-space-mode=\"label-alignment\">\
                     <style:list-level-label-alignment text:label-followed-by=\"listtab\" \
                     text:list-tab-stop-position=\"{indent}\" fo:text-indent=\"-18pt\" \
                     fo:margin-left=\"{indent}\"/></style:list-level-properties>"
                );
                match ordered {
                    Some(o) => {
                        let _ = write!(
                            out,
                            "<text:list-level-style-number text:level=\"{level}\" style:num-suffix=\".\" \
                             style:num-format=\"{}\" text:start-value=\"{}\">{props}</text:list-level-style-number>",
                            num_format(o.style),
                            o.start.max(1)
                        );
                    }
                    None => {
                        let _ = write!(
                            out,
                            "<text:list-level-style-bullet text:level=\"{level}\" \
                             text:bullet-char=\"\u{2022}\">{props}</text:list-level-style-bullet>"
                        );
                    }
                }
            }
            out.push_str("</text:list-style>");
        }
        let text_width = self.text_width();
        for (i, widths) in self.tables.iter().enumerate() {
            let n = i + 1;
            match self.table_place.get(i).copied().flatten() {
                // A table laid out as its source was: its own width, from its
                // own left.
                Some(indent) => {
                    let _ = write!(
                        out,
                        "<style:style style:name=\"Tbl{n}\" style:family=\"table\">\
                         <style:table-properties style:width=\"{}\" fo:margin-left=\"{}\" table:align=\"left\"/></style:style>",
                        pt(widths.iter().sum()),
                        pt(indent)
                    );
                }
                None => {
                    let _ = write!(
                        out,
                        "<style:style style:name=\"Tbl{n}\" style:family=\"table\">\
                         <style:table-properties style:width=\"{}\" table:align=\"margins\"/></style:style>",
                        pt(text_width)
                    );
                }
            }
            for (c, w) in widths.iter().enumerate() {
                let _ = write!(
                    out,
                    "<style:style style:name=\"Tbl{n}.C{}\" style:family=\"table-column\">\
                     <style:table-column-properties style:column-width=\"{}\"/></style:style>",
                    c + 1,
                    pt(*w)
                );
            }
        }
        if !self.tables.is_empty() {
            out.push_str(
                "<style:style style:name=\"TblCell\" style:family=\"table-cell\">\
                 <style:table-cell-properties fo:padding=\"3pt\" fo:border=\"0.5pt solid #808080\"/></style:style>",
            );
        }
        for (i, props) in self.cell_styles.iter().enumerate() {
            let _ = write!(
                out,
                "<style:style style:name=\"C{}\" style:family=\"table-cell\">\
                 <style:table-cell-properties{props}/></style:style>",
                i + 1
            );
        }
        for (i, h) in self.row_styles.iter().enumerate() {
            let _ = write!(
                out,
                "<style:style style:name=\"R{}\" style:family=\"table-row\">\
                 <style:table-row-properties style:min-row-height=\"{}\"/></style:style>",
                i + 1,
                pt(*h as f32 / 20.0)
            );
        }
        for (i, (n, gap)) in self.sections.iter().enumerate() {
            let _ = write!(
                out,
                "<style:style style:name=\"Sect{}\" style:family=\"section\"><style:section-properties>\
                 <style:columns fo:column-count=\"{n}\" fo:column-gap=\"{}\"/></style:section-properties></style:style>",
                i + 1,
                pt(*gap)
            );
        }
        for (i, props) in self.float_styles.iter().enumerate() {
            let _ = write!(
                out,
                "<style:style style:name=\"fl{}\" style:family=\"graphic\"><style:graphic-properties {props}/></style:style>",
                i + 1
            );
        }
        if self.frames > 0 {
            out.push_str(
                "<style:style style:name=\"fr1\" style:family=\"graphic\">\
                 <style:graphic-properties style:wrap=\"none\" style:vertical-pos=\"top\" \
                 style:vertical-rel=\"baseline\"/></style:style>",
            );
        }
        let _ = write!(
            out,
            "</office:automatic-styles><office:body><office:text>{body}</office:text></office:body></office:document-content>"
        );
        out
    }

    /// The name of the paragraph style that has `base`'s look, `align` and
    /// the paragraph look `look`.
    fn para_style_with(
        &mut self,
        base: &'static str,
        align: Align,
        look: Option<&BlockLook>,
    ) -> String {
        let props = look.map(para_props).unwrap_or_default();
        if align == Align::Left && props.is_empty() {
            return base.to_string();
        }
        let key = (base, align, props);
        let at = match self.para_index.get(&key) {
            Some(&i) => i,
            None if self.para_styles.len() >= MAX_STYLES => return base.to_string(),
            None => {
                self.para_styles.push(key.clone());
                self.para_index.insert(key, self.para_styles.len() - 1);
                self.para_styles.len() - 1
            }
        };
        format!("P{}", at + 1)
    }

    fn text_style(&mut self, style: Style) -> String {
        let index_key = (style, self.run_look.as_ref().map(run_props));
        let at = match self.text_index.get(&index_key) {
            Some(&i) => i,
            None => {
                // Past the most styles, a run's look is left out; its marks stay.
                let key: (Style, Option<RunLook>) = if self.text_styles.len() >= MAX_STYLES {
                    if let Some(&i) = self.text_index.get(&(style, None)) {
                        return format!("T{}", i + 1);
                    }
                    (style, None)
                } else {
                    (style, self.run_look.clone())
                };
                let index_key = (key.0, key.1.as_ref().map(run_props));
                self.text_styles.push(key);
                self.text_index
                    .insert(index_key, self.text_styles.len() - 1);
                self.text_styles.len() - 1
            }
        };
        format!("T{}", at + 1)
    }

    /// The name of a cell style with these lines and shade.
    fn cell_style(&mut self, look: &CellLook, pad: Option<f32>) -> String {
        let mut props = String::new();
        // A table laid out as on a page is padded at its cells' sides only,
        // as in Word, so its rows are as high as there.
        match pad {
            Some(p) => {
                let p = pt(p.clamp(0.0, 100.0));
                let _ = write!(
                    props,
                    " fo:padding-left=\"{p}\" fo:padding-right=\"{p}\" fo:padding-top=\"0pt\" fo:padding-bottom=\"0pt\""
                );
            }
            None => {
                let _ = write!(props, " fo:padding=\"3pt\"");
            }
        }
        for (side, b) in [
            ("top", look.top),
            ("bottom", look.bottom),
            ("left", look.left),
            ("right", look.right),
        ] {
            let _ = write!(props, " fo:border-{side}=\"{}\"", border(b));
        }
        if let Some(c) = look.shade {
            let _ = write!(props, " fo:background-color=\"#{}\"", hex(c));
        }
        let at = match self.cell_styles.iter().position(|s| *s == props) {
            Some(i) => i,
            None if self.cell_styles.len() >= MAX_STYLES => return "TblCell".to_owned(),
            None => {
                self.cell_styles.push(props);
                self.cell_styles.len() - 1
            }
        };
        format!("C{}", at + 1)
    }

    /// The name of a row style with this least height, in twentieths of a point.
    fn row_style(&mut self, height: u32) -> Option<String> {
        let at = match self.row_styles.iter().position(|h| *h == height) {
            Some(i) => i,
            None if self.row_styles.len() >= MAX_STYLES => return None,
            None => {
                self.row_styles.push(height);
                self.row_styles.len() - 1
            }
        };
        Some(format!("R{}", at + 1))
    }

    pub(super) fn blocks(&mut self, blocks: &[Block], out: &mut String) {
        self.blocks_in(blocks, BODY, out);
        if self.in_section {
            out.push_str("</text:section>");
            self.in_section = false;
        }
    }

    /// Starts a part of the page in other columns where a block's look says.
    fn switch_columns(&mut self, look: Option<&BlockLook>, out: &mut String) {
        let Some((n, gap)) = look.and_then(|l| l.columns) else {
            return;
        };
        if self.in_section {
            out.push_str("</text:section>");
            self.in_section = false;
        }
        if n > 1 && self.sections.len() < MAX_STYLES {
            self.sections.push((n.min(MAX_COLUMNS), gap.max(0.0)));
            let k = self.sections.len();
            let _ = write!(
                out,
                "<text:section text:style-name=\"Sect{k}\" text:name=\"Section{k}\">"
            );
            self.in_section = true;
        }
    }

    fn blocks_in(&mut self, blocks: &[Block], ctx: Ctx, out: &mut String) {
        for block in blocks {
            self.block(block, ctx, out);
        }
    }

    fn block(&mut self, block: &Block, ctx: Ctx, out: &mut String) {
        let look = block.look();
        // Columns change only between blocks of the body; a list changes
        // them where its first item says.
        if ctx.base == BODY.base && !self.in_note && !self.in_float {
            let first_item = match block.plain() {
                Block::List { items, .. } => {
                    items.first().and_then(|i| i.first()).and_then(Block::look)
                }
                _ => None,
            };
            self.switch_columns(look.or(first_item), out);
        }
        match block.plain() {
            Block::Styled { .. } => {}
            Block::Heading { level, content, id } => {
                let level = (*level).clamp(1, 6);
                let base: &'static str = HEADINGS[usize::from(level) - 1];
                let style = match look {
                    Some(l) => {
                        let align = l.align.unwrap_or(Align::Left);
                        self.para_style_with(base, align, Some(l))
                    }
                    None => base.to_owned(),
                };
                let _ = write!(
                    out,
                    "<text:h text:style-name=\"{style}\" text:outline-level=\"{level}\">"
                );
                let id = id.as_deref().filter(|i| !i.is_empty());
                if let Some(id) = id {
                    let _ = write!(
                        out,
                        "<text:bookmark-start text:name=\"{}\"/>",
                        escape_attr(id)
                    );
                }
                self.inlines(content, Style::empty(), false, out);
                if let Some(id) = id {
                    let _ = write!(
                        out,
                        "<text:bookmark-end text:name=\"{}\"/>",
                        escape_attr(id)
                    );
                }
                out.push_str("</text:h>");
            }
            Block::Paragraph { content, align } => {
                let align = if *align == Align::Left {
                    ctx.align
                } else {
                    *align
                };
                let align = look.and_then(|l| l.align).unwrap_or(align);
                self.paragraph_with(ctx.base, align, look, content, out);
            }
            Block::List { ordered, items } => self.list(*ordered, items, ctx, out),
            Block::Table(table) => {
                // Space before a table is space after an empty paragraph.
                if let Some(l) = look
                    .filter(|l| l.space_before_pt.is_some_and(|v| v > 0.0) || l.page_break_before)
                {
                    let spacer = BlockLook {
                        space_before_pt: l.space_before_pt,
                        space_after_pt: Some(0.0),
                        line_pt: Some(1.0),
                        page_break_before: l.page_break_before,
                        ..BlockLook::default()
                    };
                    self.paragraph_with(ctx.base, Align::Left, Some(&spacer), &[], out);
                }
                self.table(table, ctx, out)
            }
            Block::Quote(inner) => {
                let quote = Ctx {
                    base: "Quotations",
                    ..ctx
                };
                self.blocks_in(inner, quote, out);
            }
            Block::Code { text, .. } => {
                out.push_str("<text:p text:style-name=\"Preformatted_20_Text\">");
                self.text_parts(text, out);
                out.push_str("</text:p>");
            }
            Block::Rule => out.push_str("<text:p text:style-name=\"Horizontal_20_Line\"/>"),
            Block::PageBreak => out.push_str("<text:p text:style-name=\"Page_20_Break\"/>"),
        }
    }

    fn paragraph(
        &mut self,
        base: &'static str,
        align: Align,
        content: &[Inline],
        out: &mut String,
    ) {
        self.paragraph_with(base, align, None, content, out);
    }

    fn paragraph_with(
        &mut self,
        base: &'static str,
        align: Align,
        look: Option<&BlockLook>,
        content: &[Inline],
        out: &mut String,
    ) {
        // LibreOffice cuts off what hangs below a line of fixed height, and
        // an underscore hangs lowest: a line of them takes the font's height.
        let roomy;
        let look = match look {
            Some(l) if l.line_pt.is_some() && underscores(content) => {
                roomy = BlockLook {
                    line_pt: None,
                    ..l.clone()
                };
                Some(&roomy)
            }
            other => other,
        };
        let style = self.para_style_with(base, align, look);
        if content.is_empty() {
            let _ = write!(out, "<text:p text:style-name=\"{style}\"/>");
            return;
        }
        let _ = write!(out, "<text:p text:style-name=\"{style}\">");
        self.inlines(content, Style::empty(), false, out);
        out.push_str("</text:p>");
    }

    fn list(&mut self, ordered: Option<Ordered>, items: &[Vec<Block>], ctx: Ctx, out: &mut String) {
        let text_at = items.first().and_then(|i| i.first()).and_then(|b| match b {
            Block::Styled { look, .. } => look.indent_left_pt,
            _ => None,
        });
        self.lists.push((ordered, text_at));
        let _ = write!(out, "<text:list text:style-name=\"L{}\">", self.lists.len());
        let item_ctx = Ctx {
            base: "List_20_Contents",
            ..ctx
        };
        for item in items {
            out.push_str("<text:list-item>");
            let start = out.len();
            self.blocks_in(item, item_ctx, out);
            if out.len() == start {
                out.push_str("<text:p text:style-name=\"List_20_Contents\"/>");
            }
            out.push_str("</text:list-item>");
        }
        out.push_str("</text:list>");
    }

    fn table(&mut self, table: &Table, ctx: Ctx, out: &mut String) {
        if !table.caption.is_empty() {
            self.paragraph("Caption", Align::Left, &table.caption, out);
        }
        if table.rows.is_empty() {
            // A table with no row is not written.
            return;
        }
        let plan = layout(&table.rows);
        let ncols = plan.iter().map(|r| r.width).max().unwrap_or(0).max(1);
        let tlook = table.look.as_deref();
        let total = tlook
            .and_then(|l| l.width_pt)
            .filter(|w| *w > 0.0 && w.is_finite())
            .unwrap_or_else(|| self.text_width());
        let widths: Vec<f32> = if table.widths.len() == ncols
            && table.widths.iter().all(|w| *w > 0.0 && w.is_finite())
        {
            let sum: f32 = table.widths.iter().sum();
            table.widths.iter().map(|w| w / sum * total).collect()
        } else {
            vec![total / ncols as f32; ncols]
        };
        self.tables.push(widths);
        self.table_place
            .push(tlook.map(|l| l.indent_pt.filter(|v| v.is_finite()).unwrap_or(0.0)));
        let n = self.tables.len();
        let _ = write!(
            out,
            "<table:table table:name=\"Table{n}\" table:style-name=\"Tbl{n}\">"
        );
        for c in 1..=ncols {
            let _ = write!(
                out,
                "<table:table-column table:style-name=\"Tbl{n}.C{c}\"/>"
            );
        }
        let head = table.head_rows.min(plan.len());
        if head > 0 {
            out.push_str("<table:table-header-rows>");
        }
        for (r, row) in plan.iter().enumerate() {
            let height = tlook
                .and_then(|l| l.row_heights_pt.get(r))
                .filter(|h| h.is_finite() && **h > 0.0)
                .map(|h| (h * 20.0).round().min(31_680.0) as u32);
            match height.and_then(|h| self.row_style(h)) {
                Some(name) => {
                    let _ = write!(out, "<table:table-row table:style-name=\"{name}\">");
                }
                None => out.push_str("<table:table-row>"),
            }
            for placed in &row.cells {
                match placed {
                    Placed::Cell(i) => {
                        let cell = &table.rows[r][*i];
                        let span = cell.col_span.clamp(1, 63);
                        let rows_left = (plan.len() - r) as u32;
                        let down = cell.row_span.clamp(1, rows_left.max(1));
                        let style = match tlook {
                            Some(l) => {
                                let cl = l.cells.get(r).and_then(|c| c.get(*i)).copied().unwrap_or_default();
                                self.cell_style(&cl, l.cell_pad_pt)
                            }
                            None => "TblCell".to_owned(),
                        };
                        let _ = write!(
                            out,
                            "<table:table-cell table:style-name=\"{style}\" office:value-type=\"string\""
                        );
                        if span > 1 {
                            let _ = write!(out, " table:number-columns-spanned=\"{span}\"");
                        }
                        if down > 1 {
                            let _ = write!(out, " table:number-rows-spanned=\"{down}\"");
                        }
                        out.push('>');
                        self.cell(cell, ctx, out);
                        out.push_str("</table:table-cell>");
                        for _ in 1..span {
                            out.push_str("<table:covered-table-cell/>");
                        }
                    }
                    Placed::Cont(span) => {
                        for _ in 0..*span {
                            out.push_str("<table:covered-table-cell/>");
                        }
                    }
                    Placed::Pad => out.push_str(
                        "<table:table-cell table:style-name=\"TblCell\" office:value-type=\"string\">\
                         <text:p text:style-name=\"Table_20_Contents\"/></table:table-cell>",
                    ),
                }
            }
            out.push_str("</table:table-row>");
            if head > 0 && r + 1 == head {
                out.push_str("</table:table-header-rows>");
            }
        }
        out.push_str("</table:table>");
    }

    fn cell(&mut self, cell: &Cell, ctx: Ctx, out: &mut String) {
        let cell_ctx = Ctx {
            base: if ctx.base == "Quotations" {
                ctx.base
            } else {
                "Table_20_Contents"
            },
            align: cell.align,
        };
        let start = out.len();
        self.blocks_in(&cell.blocks, cell_ctx, out);
        if out.len() == start {
            out.push_str("<text:p text:style-name=\"Table_20_Contents\"/>");
        }
    }

    // -- inlines ----------------------------------------------------------

    /// Writes text, turning tabs and line ends into their elements. A space
    /// is written as itself only after a character that is not a space; every
    /// other space is a `text:s`, which is never collapsed.
    fn text_parts(&self, text: &str, out: &mut String) {
        let mut piece = String::new();
        let mut spaces = 0usize;
        // Whether the last thing written is a character that a space may
        // follow as itself.
        let mut after_char = false;
        let flush = |piece: &mut String, out: &mut String| {
            if !piece.is_empty() {
                out.push_str(&escape(piece));
                piece.clear();
            }
        };
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c == ' ' {
                spaces += 1;
                if chars.peek() == Some(&' ') {
                    continue;
                }
                let run = std::mem::take(&mut spaces);
                if after_char {
                    piece.push(' ');
                    flush(&mut piece, out);
                    if run > 1 {
                        let _ = write!(out, "<text:s text:c=\"{}\"/>", run - 1);
                    }
                } else {
                    flush(&mut piece, out);
                    let _ = write!(out, "<text:s text:c=\"{run}\"/>");
                }
                after_char = false;
                continue;
            }
            match c {
                '\t' => {
                    flush(&mut piece, out);
                    out.push_str("<text:tab/>");
                    after_char = false;
                }
                '\n' => {
                    flush(&mut piece, out);
                    out.push_str("<text:line-break/>");
                    after_char = false;
                }
                '\r' => {}
                c => {
                    piece.push(c);
                    after_char = true;
                }
            }
        }
        flush(&mut piece, out);
    }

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
                    let saved = self.run_look.replace((**look).clone());
                    self.inlines(content, extra, in_link, out);
                    self.run_look = saved;
                }
                Inline::Text { text, style } => {
                    let style = *style | extra;
                    if style.is_empty() && self.run_look.is_none() {
                        self.text_parts(text, out);
                    } else {
                        let name = self.text_style(style);
                        let _ = write!(out, "<text:span text:style-name=\"{name}\">");
                        self.text_parts(text, out);
                        out.push_str("</text:span>");
                    }
                }
                Inline::Link { href, content } => {
                    let target = if in_link { None } else { clean_href(href) };
                    match target {
                        Some(t) => {
                            let _ = write!(
                                out,
                                "<text:a xlink:type=\"simple\" xlink:href=\"{}\" \
                                 text:style-name=\"Internet_20_link\" \
                                 text:visited-style-name=\"Visited_20_Internet_20_Link\">",
                                escape_attr(&t)
                            );
                            self.inlines(content, extra, true, out);
                            out.push_str("</text:a>");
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
                Inline::Break => out.push_str("<text:line-break/>"),
                Inline::Note(blocks) => self.note(blocks, out),
                Inline::Anchor(name) => {
                    let _ = write!(out, "<text:bookmark text:name=\"{}\"/>", escape_attr(name));
                }
            }
        }
    }

    /// The name of the graphic style with the properties `props`.
    fn float_style(&mut self, props: String) -> Option<String> {
        if let Some(&i) = self.float_index.get(&props) {
            return Some(format!("fl{}", i + 1));
        }
        if self.float_styles.len() >= MAX_STYLES {
            return None;
        }
        self.float_styles.push(props.clone());
        let i = self.float_styles.len() - 1;
        self.float_index.insert(props, i);
        Some(format!("fl{}", i + 1))
    }

    /// A float, anchored to the paragraph it is in and set where it says on
    /// the page.
    fn float(&mut self, f: &Float, out: &mut String) {
        let mut props = format!(
            "style:wrap=\"run-through\" style:run-through=\"{}\" style:vertical-pos=\"from-top\" \
             style:vertical-rel=\"page\" style:horizontal-pos=\"from-left\" style:horizontal-rel=\"page\" \
             fo:padding=\"0pt\" fo:border=\"none\" draw:fill=\"none\"",
            if f.behind { "background" } else { "foreground" }
        );
        match &f.content {
            FloatContent::Line { color, width_pt } => {
                let _ = write!(
                    props,
                    " draw:stroke=\"solid\" svg:stroke-color=\"#{}\" svg:stroke-width=\"{}\"",
                    hex(*color),
                    pt(*width_pt)
                );
            }
            FloatContent::Text(_) if f.turn_deg.abs() > 0.01 => props.push_str(
                " draw:stroke=\"none\" draw:textarea-horizontal-align=\"center\" \
                 draw:textarea-vertical-align=\"top\" fo:wrap-option=\"no-wrap\" \
                 fo:padding-top=\"0pt\" fo:padding-bottom=\"0pt\" fo:padding-left=\"0pt\" fo:padding-right=\"0pt\"",
            ),
            _ => props.push_str(" draw:stroke=\"none\""),
        }
        let Some(style) = self.float_style(props) else {
            let shown = f.as_inlines();
            return self.inlines(&shown, Style::empty(), false, out);
        };
        self.frames += 1;
        let n = self.frames;
        let z = if f.behind { 0 } else { n };
        let (x, y, w, h) = (f.x_pt, f.y_pt, f.width_pt.max(0.0), f.height_pt.max(0.0));
        match &f.content {
            FloatContent::Picture { media, alt } => {
                let Some(file) = self.image_file(*media) else {
                    return;
                };
                let name = self.images[file].0.clone();
                let _ = write!(
                    out,
                    "<draw:frame draw:style-name=\"{style}\" draw:name=\"Image{n}\" text:anchor-type=\"paragraph\" \
                     svg:x=\"{}\" svg:y=\"{}\" svg:width=\"{}\" svg:height=\"{}\" draw:z-index=\"{z}\">\
                     <draw:image xlink:href=\"Pictures/{name}\" xlink:type=\"simple\" xlink:show=\"embed\" \
                     xlink:actuate=\"onLoad\"/>",
                    pt(x),
                    pt(y),
                    pt(w),
                    pt(h)
                );
                if !alt.is_empty() {
                    let _ = write!(out, "<svg:desc>{}</svg:desc>", escape(alt));
                }
                out.push_str("</draw:frame>");
            }
            FloatContent::Line { .. } => {
                let _ = write!(
                    out,
                    "<draw:line draw:style-name=\"{style}\" draw:name=\"Line{n}\" text:anchor-type=\"paragraph\" \
                     svg:x1=\"{}\" svg:y1=\"{}\" svg:x2=\"{}\" svg:y2=\"{}\" draw:z-index=\"{z}\"><text:p/></draw:line>",
                    pt(x),
                    pt(y),
                    pt(x + w),
                    pt(y + h)
                );
            }
            FloatContent::Text(blocks) => {
                let mut text = String::new();
                let saved = (self.in_float, self.run_look.take());
                self.in_float = true;
                self.blocks_in(blocks, BODY, &mut text);
                self.in_float = saved.0;
                self.run_look = saved.1;
                if f.turn_deg.abs() > 0.01 {
                    // Turned about its middle: ODF turns a shape about its
                    // top left, then moves it.
                    let a = f64::from(f.turn_deg).to_radians();
                    let (hw, hh) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
                    let (cx, cy) = (f64::from(x) + hw, f64::from(y) + hh);
                    let (tx, ty) = (
                        cx - (hw * a.cos() - hh * a.sin()),
                        cy - (hw * a.sin() + hh * a.cos()),
                    );
                    let _ = write!(
                        out,
                        "<draw:custom-shape draw:style-name=\"{style}\" draw:name=\"Shape{n}\" text:anchor-type=\"paragraph\" \
                         svg:width=\"{}\" svg:height=\"{}\" draw:transform=\"rotate ({}) translate ({} {})\" draw:z-index=\"{z}\">\
                         {text}<draw:enhanced-geometry svg:viewBox=\"0 0 21600 21600\" draw:type=\"rectangle\" \
                         draw:enhanced-path=\"M 0 0 L 21600 0 21600 21600 0 21600 0 0 Z N\"/></draw:custom-shape>",
                        pt(w),
                        pt(h),
                        (-a * 1_000_000.0).round() / 1_000_000.0,
                        pt(tx as f32),
                        pt(ty as f32)
                    );
                } else {
                    let _ = write!(
                        out,
                        "<draw:frame draw:style-name=\"{style}\" draw:name=\"Text{n}\" text:anchor-type=\"paragraph\" \
                         svg:x=\"{}\" svg:y=\"{}\" svg:width=\"{}\" draw:z-index=\"{z}\">\
                         <draw:text-box fo:min-height=\"{}\">{text}</draw:text-box></draw:frame>",
                        pt(x),
                        pt(y),
                        pt(w),
                        pt(h)
                    );
                }
            }
        }
    }

    fn note(&mut self, blocks: &[Block], out: &mut String) {
        if self.in_note {
            // A note inside a note has nowhere to go; its text stays inline.
            let text = plain_blocks(blocks);
            self.text_parts(&format!("[{text}]"), out);
            return;
        }
        self.notes += 1;
        let n = self.notes;
        let _ = write!(
            out,
            "<text:note text:id=\"ftn{n}\" text:note-class=\"footnote\">\
             <text:note-citation>{n}</text:note-citation><text:note-body>"
        );
        self.in_note = true;
        let ctx = Ctx {
            base: "Footnote",
            align: Align::Left,
        };
        let start = out.len();
        self.blocks_in(blocks, ctx, out);
        if out.len() == start {
            out.push_str("<text:p text:style-name=\"Footnote\"/>");
        }
        self.in_note = false;
        out.push_str("</text:note-body></text:note>");
    }

    /// The file that a picture is written to, or `None` when it cannot be
    /// shown (bytes that do not decode, or an SVG that is not plain SVG).
    fn image_file(&mut self, id: MediaId) -> Option<usize> {
        if let Some(found) = self.image_files.get(&id) {
            return *found;
        }
        let found = self.media.get(id).and_then(|item| {
            let (ext, mime, bytes): (&str, &'static str, Vec<u8>) = match item.mime.as_str() {
                "image/png" => ("png", "image/png", item.bytes.clone()),
                "image/jpeg" => ("jpg", "image/jpeg", item.bytes.clone()),
                "image/gif" => ("gif", "image/gif", item.bytes.clone()),
                mime if mime.starts_with("image/svg") => {
                    // Written as it is, when it is plain SVG text with a size.
                    crate::media::looks_like_svg(&item.bytes)
                        .then(|| crate::media::svg_size_pt(&item.bytes))
                        .flatten()?;
                    ("svg", "image/svg+xml", item.bytes.clone())
                }
                _ => {
                    let img = image::load_from_memory(&item.bytes).ok()?;
                    let mut png = Cursor::new(Vec::new());
                    img.write_to(&mut png, image::ImageFormat::Png).ok()?;
                    ("png", "image/png", png.into_inner())
                }
            };
            let name = format!("image{}.{ext}", self.images.len() + 1);
            self.images.push((name, mime, bytes));
            Some(self.images.len() - 1)
        });
        self.image_files.insert(id, found);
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
        let fallback = |this: &Self, out: &mut String| {
            if !alt.is_empty() {
                this.text_parts(alt, out);
            }
        };
        let Some(file) = self.image_file(id) else {
            return fallback(self, out);
        };
        let name = self.images[file].0.clone();
        let bytes = &self.images[file].2;
        let natural = if self.images[file].1 == "image/svg+xml" {
            crate::media::svg_size_pt(bytes)
        } else {
            ImageReader::new(Cursor::new(bytes))
                .with_guessed_format()
                .ok()
                .and_then(|r| r.into_dimensions().ok())
                .filter(|(w, h)| *w > 0 && *h > 0)
                .map(|(w, h)| (w as f32 * 0.75, h as f32 * 0.75))
        };
        let Some((nw, nh)) = natural else {
            return fallback(self, out);
        };
        let aspect = nh / nw;
        let (w, h) = match (width.filter(|w| *w > 0.0), height.filter(|h| *h > 0.0)) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, w * aspect),
            (None, Some(h)) => (h / aspect, h),
            (None, None) => {
                let max = self.text_width();
                if nw > max {
                    (max, max * aspect)
                } else {
                    (nw, nh)
                }
            }
        };
        self.frames += 1;
        let n = self.frames;
        let _ = write!(
            out,
            "<draw:frame draw:style-name=\"fr1\" draw:name=\"Image{n}\" text:anchor-type=\"as-char\" \
             svg:width=\"{}\" svg:height=\"{}\" draw:z-index=\"0\">\
             <draw:image xlink:href=\"Pictures/{name}\" xlink:type=\"simple\" xlink:show=\"embed\" \
             xlink:actuate=\"onLoad\"/>",
            pt(w),
            pt(h)
        );
        if !alt.is_empty() {
            let _ = write!(out, "<svg:desc>{}</svg:desc>", escape(alt));
        }
        out.push_str("</draw:frame>");
    }
}
