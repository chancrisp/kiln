//! HTML writer: one standalone HTML5 page. Pictures are embedded as `data:`
//! URIs, and notes are collected in a section at the end with links back.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::media::to_data_uri;
use crate::model::{Align, Block, Cell, Document, Inline, Media, NumStyle, Ordered, Style, Table};

const CSS: &str = "\
html { color: #1a1a1a; background: #fdfdfd; }
body { font-family: system-ui, sans-serif; line-height: 1.5; margin: 0 auto; max-width: 42em; padding: 2em 1.5em; overflow-wrap: break-word; }
h1, h2, h3, h4, h5, h6 { line-height: 1.25; margin: 1.4em 0 0.5em; }
p { margin: 0.8em 0; }
a { color: #1a5fb4; }
img { max-width: 100%; height: auto; }
ul, ol { padding-left: 1.7em; }
li > p { margin: 0.3em 0; }
blockquote { margin: 1em 0 1em 1.5em; padding-left: 1em; border-left: 3px solid #d0d0d0; color: #505050; }
code, pre { font-family: ui-monospace, Consolas, monospace; font-size: 0.9em; }
pre { background: #f3f3f3; padding: 0.8em 1em; overflow: auto; }
hr { border: none; border-top: 1px solid #b0b0b0; margin: 1.5em 0; }
table { border-collapse: collapse; margin: 1em 0; }
th, td { border: 1px solid #b8b8b8; padding: 0.3em 0.6em; vertical-align: top; }
th { background: #f0f0f0; text-align: left; }
caption { margin-bottom: 0.5em; font-style: italic; }
sup.fnref { font-size: 0.75em; }
.footnotes { border-top: 1px solid #b0b0b0; margin-top: 2em; font-size: 0.9em; }
.footnotes p { margin: 0.2em 0; }
";

/// Writes `doc` as a standalone HTML page. With `print` set the page also
/// carries the document's page size and margins as a print rule and drops the
/// reading width, so that a print run lays it out on the page.
pub fn write_html(doc: &Document, print: bool) -> String {
    let flat = crate::model::without_floats(doc);
    let doc = flat.as_ref().unwrap_or(doc);
    let mut w = HtmlWriter::new(&doc.media, false);
    for block in &doc.blocks {
        w.block(block);
    }
    w.write_notes();
    let body = w.out;

    let mut out = String::with_capacity(body.len() + CSS.len() + 512);
    out.push_str("<!DOCTYPE html>\n<html");
    if let Some(lang) = doc.meta.language.as_deref().filter(|l| !l.is_empty()) {
        let _ = write!(out, " lang=\"{}\"", escape_attr(lang));
    }
    out.push_str(">\n<head>\n<meta charset=\"utf-8\">\n");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    for author in &doc.meta.authors {
        let _ = writeln!(
            out,
            "<meta name=\"author\" content=\"{}\">",
            escape_attr(author)
        );
    }
    let _ = writeln!(
        out,
        "<title>{}</title>",
        escape_text(doc.meta.title.as_deref().unwrap_or(""))
    );
    out.push_str("<style>\n");
    out.push_str(CSS);
    if print {
        out.push_str("body { max-width: none; padding: 0; }\n");
        if let Some(p) = &doc.page {
            let _ = writeln!(
                out,
                "@page {{ size: {}pt {}pt; margin: {}pt {}pt {}pt {}pt; }}",
                p.width_pt,
                p.height_pt,
                p.margins_pt[0],
                p.margins_pt[1],
                p.margins_pt[2],
                p.margins_pt[3]
            );
        }
    }
    out.push_str("</style>\n</head>\n<body>\n");
    out.push_str(&body);
    out.push_str("</body>\n</html>\n");
    out
}

pub(crate) fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\0' => {}
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn escape_attr(s: &str) -> String {
    escape_text(s).replace('"', "&quot;")
}

/// Whether a link target may be written: http, https, mailto, an in-page
/// anchor or a relative path. Any other scheme (javascript, data and so on)
/// is not.
fn safe_href(href: &str) -> bool {
    let h: String = href
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    match h.find([':', '/', '?', '#']) {
        Some(i) if h.as_bytes()[i] == b':' => {
            let scheme = &h[..i];
            scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                && matches!(scheme, "http" | "https" | "mailto")
        }
        _ => true,
    }
}

fn align_style(align: Align) -> &'static str {
    match align {
        Align::Left => "",
        Align::Center => " style=\"text-align:center\"",
        Align::Right => " style=\"text-align:right\"",
        Align::Justify => " style=\"text-align:justify\"",
    }
}

fn pt(v: f32) -> String {
    let px = (v * 4.0 / 3.0 * 100.0).round() / 100.0;
    format!("{px}")
}

/// How a page of an EPUB differs from a standalone page: it is XHTML, its
/// pictures are files in the package, its notes are endnotes in a file of
/// their own, and a link to an anchor in another chapter names that chapter.
pub(crate) struct EpubMode<'a> {
    /// The path of each picture from the page's folder, by media index.
    pub(crate) pictures: &'a [String],
    /// The number of notes that earlier pages hold.
    pub(crate) note_base: usize,
    /// The file name of this page.
    pub(crate) file: &'a str,
    /// The file name of the notes page.
    pub(crate) notes_file: &'a str,
    /// The file name of the chapter that holds each anchor.
    pub(crate) anchors: &'a HashMap<String, String>,
}

/// Writes blocks as HTML. With `inline_notes` set, a note is written as its
/// text in brackets instead of as an entry in the notes section; a table
/// that Markdown carries as an HTML block uses that.
pub(crate) struct HtmlWriter<'a> {
    pub(crate) out: String,
    media: &'a Media,
    notes: Vec<&'a [Block]>,
    inline_notes: bool,
    pub(crate) epub: Option<EpubMode<'a>>,
}

impl<'a> HtmlWriter<'a> {
    pub(crate) fn new(media: &'a Media, inline_notes: bool) -> Self {
        HtmlWriter {
            out: String::new(),
            media,
            notes: Vec::new(),
            inline_notes,
            epub: None,
        }
    }

    /// A writer for a page of an EPUB.
    pub(crate) fn for_epub(media: &'a Media, mode: EpubMode<'a>) -> Self {
        let mut w = HtmlWriter::new(media, false);
        w.epub = Some(mode);
        w
    }

    /// The notes that the page refers to, in order.
    pub(crate) fn take_notes(&mut self) -> Vec<&'a [Block]> {
        std::mem::take(&mut self.notes)
    }

    /// The end of an empty element.
    fn void(&mut self) {
        self.out
            .push_str(if self.epub.is_some() { "/>" } else { ">" });
    }

    pub(crate) fn block(&mut self, block: &'a Block) {
        match block.plain() {
            Block::Styled { .. } => {}
            Block::Heading { level, content, id } => {
                let level = (*level).clamp(1, 6);
                let _ = write!(self.out, "<h{level}");
                if let Some(id) = id {
                    let _ = write!(self.out, " id=\"{}\"", escape_attr(id));
                }
                self.out.push('>');
                self.inlines(content);
                let _ = writeln!(self.out, "</h{level}>");
            }
            Block::Paragraph { content, align } => {
                let _ = write!(self.out, "<p{}>", align_style(*align));
                self.inlines(content);
                self.out.push_str("</p>\n");
            }
            Block::List { ordered, items } => self.list(ordered.as_ref(), items),
            Block::Table(table) => self.table(table),
            Block::Quote(inner) => {
                self.out.push_str("<blockquote>\n");
                for b in inner {
                    self.block(b);
                }
                self.out.push_str("</blockquote>\n");
            }
            Block::Code { text, lang } => {
                self.out.push_str("<pre><code");
                if let Some(l) = lang.as_deref().filter(|l| !l.is_empty()) {
                    let _ = write!(self.out, " class=\"language-{}\"", escape_attr(l));
                }
                let _ = writeln!(self.out, ">{}</code></pre>", escape_text(text));
            }
            Block::Rule => {
                self.out.push_str("<hr");
                self.void();
                self.out.push('\n');
            }
            Block::PageBreak => self
                .out
                .push_str("<div style=\"break-after:page\"></div>\n"),
        }
    }

    fn list(&mut self, ordered: Option<&Ordered>, items: &'a [Vec<Block>]) {
        match ordered {
            None => self.out.push_str("<ul>\n"),
            Some(o) => {
                self.out.push_str("<ol");
                if o.start != 1 {
                    let _ = write!(self.out, " start=\"{}\"", o.start);
                }
                match o.style {
                    NumStyle::Decimal => {}
                    NumStyle::LowerAlpha => self.out.push_str(" type=\"a\""),
                    NumStyle::UpperAlpha => self.out.push_str(" type=\"A\""),
                    NumStyle::LowerRoman => self.out.push_str(" type=\"i\""),
                    NumStyle::UpperRoman => self.out.push_str(" type=\"I\""),
                }
                self.out.push_str(">\n");
            }
        }
        for item in items {
            self.out.push_str("<li>");
            self.cell_content(item);
            self.out.push_str("</li>\n");
        }
        self.out.push_str(if ordered.is_some() {
            "</ol>\n"
        } else {
            "</ul>\n"
        });
    }

    /// The content of a list item or a table cell: a lone left-aligned
    /// paragraph is written without its `<p>`.
    fn cell_content(&mut self, blocks: &'a [Block]) {
        match blocks {
            [Block::Paragraph {
                content,
                align: Align::Left,
            }] => self.inlines(content),
            _ => {
                self.out.push('\n');
                for b in blocks {
                    self.block(b);
                }
            }
        }
    }

    pub(crate) fn table(&mut self, table: &'a Table) {
        self.out.push_str("<table>\n");
        if !table.caption.is_empty() {
            self.out.push_str("<caption>");
            self.inlines(&table.caption);
            self.out.push_str("</caption>\n");
        }
        let head = table.head_rows.min(table.rows.len());
        if head > 0 {
            self.out.push_str("<thead>\n");
            for row in &table.rows[..head] {
                self.row(row, true);
            }
            self.out.push_str("</thead>\n");
        }
        if head < table.rows.len() {
            self.out.push_str("<tbody>\n");
            for row in &table.rows[head..] {
                self.row(row, false);
            }
            self.out.push_str("</tbody>\n");
        }
        self.out.push_str("</table>\n");
    }

    fn row(&mut self, row: &'a [Cell], head: bool) {
        self.out.push_str("<tr>");
        let tag = if head { "th" } else { "td" };
        for cell in row {
            let _ = write!(self.out, "<{tag}");
            if cell.col_span > 1 {
                let _ = write!(self.out, " colspan=\"{}\"", cell.col_span);
            }
            if cell.row_span > 1 {
                let _ = write!(self.out, " rowspan=\"{}\"", cell.row_span);
            }
            self.out.push_str(align_style(cell.align));
            self.out.push('>');
            self.cell_content(&cell.blocks);
            let _ = write!(self.out, "</{tag}>");
        }
        self.out.push_str("</tr>\n");
    }

    fn inlines(&mut self, inlines: &'a [Inline]) {
        for inline in inlines {
            self.inline(inline);
        }
    }

    fn inline(&mut self, inline: &'a Inline) {
        match inline {
            Inline::Float(_) => {} // Floats are made what they hold before a document gets here.
            Inline::Span { content, .. } => {
                for i in content {
                    self.inline(i);
                }
            }
            Inline::Text { text, style } => {
                let tags = open_tags(*style);
                for t in &tags {
                    self.out.push_str(t);
                }
                self.out.push_str(&escape_text(text));
                for t in tags.iter().rev() {
                    self.out.push_str(&close_tag(t));
                }
            }
            Inline::Link { href, content } => {
                if safe_href(href) {
                    let href = self.link_target(href);
                    let _ = write!(self.out, "<a href=\"{}\">", escape_attr(&href));
                    self.inlines(content);
                    self.out.push_str("</a>");
                } else {
                    self.inlines(content);
                }
            }
            Inline::Image {
                media,
                alt,
                width_pt,
                height_pt,
            } => match self.media.get(*media) {
                Some(item) => {
                    let src = match &self.epub {
                        Some(mode) => mode
                            .pictures
                            .get(media.0 as usize)
                            .cloned()
                            .unwrap_or_default(),
                        None => to_data_uri(&item.mime, &item.bytes),
                    };
                    let _ = write!(
                        self.out,
                        "<img src=\"{}\" alt=\"{}\"",
                        escape_attr(&src),
                        escape_attr(alt)
                    );
                    if let Some(w) = width_pt {
                        let _ = write!(self.out, " width=\"{}\"", pt(*w));
                    }
                    if let Some(h) = height_pt {
                        let _ = write!(self.out, " height=\"{}\"", pt(*h));
                    }
                    self.void();
                }
                None => self.out.push_str(&escape_text(alt)),
            },
            Inline::Break => {
                self.out.push_str("<br");
                self.void();
            }
            Inline::Note(blocks) => {
                if self.inline_notes {
                    let text = crate::write::plain_blocks(blocks);
                    let _ = write!(self.out, "[{}]", escape_text(&text));
                } else if let Some(mode) = &self.epub {
                    self.notes.push(blocks);
                    let n = mode.note_base + self.notes.len();
                    let _ = write!(
                        self.out,
                        "<sup class=\"fnref\"><a epub:type=\"noteref\" role=\"doc-noteref\" id=\"fnref{n}\" href=\"{}#fn{n}\">{n}</a></sup>",
                        escape_attr(mode.notes_file)
                    );
                } else {
                    self.notes.push(blocks);
                    let n = self.notes.len();
                    let _ = write!(
                        self.out,
                        "<sup class=\"fnref\"><a role=\"doc-noteref\" id=\"fnref{n}\" href=\"#fn{n}\">{n}</a></sup>"
                    );
                }
            }
            Inline::Anchor(name) => {
                let _ = write!(self.out, "<a id=\"{}\"></a>", escape_attr(name));
            }
        }
    }

    /// Writes the blocks of one note, with `back` (a link back to the place
    /// that refers to the note) at the end of its last paragraph.
    pub(crate) fn note_body(&mut self, blocks: &'a [Block], back: &str) {
        match blocks.split_last() {
            Some((Block::Paragraph { content, align }, before)) => {
                self.out.push('\n');
                for b in before {
                    self.block(b);
                }
                let _ = write!(self.out, "<p{}>", align_style(*align));
                self.inlines(content);
                self.out.push_str(back);
                self.out.push_str("</p>\n");
            }
            _ => {
                self.out.push('\n');
                for b in blocks {
                    self.block(b);
                }
                let _ = writeln!(self.out, "<p>{}</p>", back.trim_start());
            }
        }
    }

    /// The target of a link. In an EPUB, a link to an anchor in another
    /// chapter names that chapter's file.
    fn link_target(&self, href: &str) -> String {
        if let (Some(mode), Some(id)) = (&self.epub, href.strip_prefix('#')) {
            if let Some(file) = mode.anchors.get(id) {
                if file != mode.file {
                    return format!("{file}#{id}");
                }
            }
        }
        href.to_string()
    }

    /// Writes the section of notes, with a link back from each.
    pub(crate) fn write_notes(&mut self) {
        if self.notes.is_empty() {
            return;
        }
        self.out
            .push_str("<section class=\"footnotes\" role=\"doc-endnotes\">\n<ol>\n");
        let mut i = 0;
        // Writing a note may add more notes, so the list is read by index.
        while i < self.notes.len() {
            let blocks = self.notes[i];
            let n = i + 1;
            let _ = write!(self.out, "<li id=\"fn{n}\" role=\"doc-endnote\">");
            let back = format!(
                " <a class=\"fnback\" role=\"doc-backlink\" href=\"#fnref{n}\">\u{21a9}</a>"
            );
            self.note_body(blocks, &back);
            self.out.push_str("</li>\n");
            i += 1;
        }
        self.out.push_str("</ol>\n</section>\n");
    }
}

fn open_tags(style: Style) -> Vec<&'static str> {
    let mut tags = Vec::new();
    if style.contains(Style::BOLD) {
        tags.push("<strong>");
    }
    if style.contains(Style::ITALIC) {
        tags.push("<em>");
    }
    if style.contains(Style::UNDERLINE) {
        tags.push("<u>");
    }
    if style.contains(Style::STRIKE) {
        tags.push("<s>");
    }
    if style.contains(Style::SUP) {
        tags.push("<sup>");
    }
    if style.contains(Style::SUB) {
        tags.push("<sub>");
    }
    if style.contains(Style::SMALLCAPS) {
        tags.push("<span style=\"font-variant:small-caps\">");
    }
    if style.contains(Style::CODE) {
        tags.push("<code>");
    }
    tags
}

fn close_tag(open: &str) -> String {
    let name: String = open[1..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    format!("</{name}>")
}
