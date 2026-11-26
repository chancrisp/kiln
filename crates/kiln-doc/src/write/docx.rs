//! DOCX writer: the smallest package that Word opens without repair.
//!
//! The same model always gives the same bytes. Zip entries carry a fixed
//! date, and every identifier is a counter.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Cursor;

use image::ImageReader;

use super::plain_blocks;
use crate::model::{
    Align, Block, BlockLook, Border, Cell, CellLook, Document, Float, FloatContent, FontKind,
    Inline, Media, MediaId, NumStyle, Ordered, PageSetup, Rgb, RunLook, RunningBit, RunningLine,
    Style, Table,
};
use crate::normalise::MAX_GRID_SPAN;
use crate::read::clean_href;
use crate::xml::{escape, escape_attr};
use crate::zipped::Writer;

const NS_W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL_TYPE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS_PKG_RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const XML_HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

/// The page of the user's locale: A4, or Letter where the locale's paper size
/// is Letter, with 72 pt margins.
pub fn paper_for_locale() -> PageSetup {
    let (width_pt, height_pt) = if locale_paper_is_letter() {
        (612.0, 792.0)
    } else {
        (595.3, 841.9)
    };
    PageSetup {
        width_pt,
        height_pt,
        margins_pt: [72.0; 4],
    }
}

#[cfg(windows)]
fn locale_paper_is_letter() -> bool {
    use windows_sys::Win32::Globalization::{
        GetLocaleInfoEx, LOCALE_IPAPERSIZE, LOCALE_RETURN_NUMBER,
    };
    let mut value: u32 = 0;
    // SAFETY: with LOCALE_RETURN_NUMBER the buffer receives one 32-bit number,
    // and its size is given in 16-bit units, so two. A null locale name means
    // the current user's locale.
    let n = unsafe {
        GetLocaleInfoEx(
            std::ptr::null(),
            LOCALE_IPAPERSIZE | LOCALE_RETURN_NUMBER,
            (&mut value as *mut u32).cast::<u16>(),
            2,
        )
    };
    n > 0 && value == 1
}

#[cfg(not(windows))]
fn locale_paper_is_letter() -> bool {
    false
}

/// Writes `doc` as a DOCX file.
pub fn write_docx(doc: &Document) -> Vec<u8> {
    let page = doc.page.unwrap_or_else(paper_for_locale);
    let mut w = DocxWriter::new(&doc.media, page);
    // The header and footer parts, named before the body so that every
    // section of it refers to them.
    let mut parts: Vec<(String, String)> = Vec::new();
    if let Some(r) = doc.running.as_deref() {
        let mut refs = String::new();
        let mut add =
            |w: &mut DocxWriter, kind: &'static str, which: &str, lines: &[RunningLine]| {
                let name = format!("{kind}{}.xml", parts.len() + 1);
                let root = if kind == "header" { "hdr" } else { "ftr" };
                let id = w.add_rel(kind, name.clone(), false);
                let _ = write!(
                    refs,
                    "<w:{kind}Reference w:type=\"{which}\" r:id=\"{id}\"/>"
                );
                parts.push((name, w.running_xml(root, lines)));
            };
        if !r.header.is_empty() {
            add(&mut w, "header", "default", &r.header);
        }
        if !r.footer.is_empty() {
            add(&mut w, "footer", "default", &r.footer);
        }
        if r.first_page_plain {
            add(&mut w, "header", "first", &[]);
            add(&mut w, "footer", "first", &[]);
        }
        w.running = Some((
            refs,
            r.first_page_plain,
            r.header_pt,
            r.footer_pt,
            r.first_number,
        ));
        w.running_parts = parts.iter().map(|(n, _)| n.clone()).collect();
    }
    let mut body = String::new();
    w.blocks(&doc.blocks, &Ctx::default(), &mut body);
    if body.ends_with("</w:tbl>") {
        body.push_str("<w:p/>");
    }
    w.section(&mut body);
    if !w.fonts.is_empty() {
        w.add_rel("fontTable", "fontTable.xml".to_owned(), false);
    }

    let mut zip = Writer::new();
    zip.deflated("[Content_Types].xml", w.content_types().as_bytes());
    zip.deflated("_rels/.rels", root_rels().as_bytes());
    zip.deflated("docProps/core.xml", core_xml(doc).as_bytes());
    zip.deflated(
        "word/document.xml",
        format!(
            "{XML_HEAD}<w:document {}><w:body>{body}</w:body></w:document>",
            w.namespaces()
        )
        .as_bytes(),
    );
    zip.deflated("word/styles.xml", styles_xml(doc).as_bytes());
    zip.deflated("word/numbering.xml", w.numbering_xml().as_bytes());
    zip.deflated(
        "word/settings.xml",
        settings_xml(doc.blocks.iter().any(|b| b.look().is_some())).as_bytes(),
    );
    zip.deflated("word/footnotes.xml", w.footnotes_xml().as_bytes());
    if !w.fonts.is_empty() {
        zip.deflated("word/fontTable.xml", w.font_table_xml().as_bytes());
    }
    zip.deflated(
        "word/_rels/document.xml.rels",
        w.rels_xml(0, &DOC_PART_RELS).as_bytes(),
    );
    if !w.rels[1].is_empty() {
        zip.deflated(
            "word/_rels/footnotes.xml.rels",
            w.rels_xml(1, &[]).as_bytes(),
        );
    }
    for (name, xml) in &parts {
        zip.deflated(&format!("word/{name}"), xml.as_bytes());
    }
    for (name, bytes) in &w.images {
        zip.deflated(&format!("word/media/{name}"), bytes);
    }
    zip.finish()
}

/// The relationships that every document part has: styles, numbering,
/// footnotes and settings, with fixed ids.
const DOC_PART_RELS: [(&str, &str, &str); 4] = [
    ("rId1", "styles", "styles.xml"),
    ("rId2", "numbering", "numbering.xml"),
    ("rId3", "footnotes", "footnotes.xml"),
    ("rId4", "settings", "settings.xml"),
];

fn root_rels() -> String {
    format!(
        "{XML_HEAD}<Relationships xmlns=\"{NS_PKG_RELS}\">\
         <Relationship Id=\"rId1\" Type=\"{REL_TYPE}/officeDocument\" Target=\"word/document.xml\"/>\
         <Relationship Id=\"rId2\" Type=\"{NS_PKG_RELS}/metadata/core-properties\" Target=\"docProps/core.xml\"/>\
         </Relationships>"
    )
}

/// Whether `date` is a W3C date: a year, optionally with a month, a day and a
/// time. Word refuses a created date that is not.
pub(super) fn is_w3cdtf(date: &str) -> bool {
    let b = date.as_bytes();
    let digits =
        |r: std::ops::Range<usize>| b.get(r).is_some_and(|s| s.iter().all(u8::is_ascii_digit));
    if !digits(0..4) {
        return false;
    }
    match b.len() {
        4 => true,
        7 => b[4] == b'-' && digits(5..7),
        10 => b[4] == b'-' && b[7] == b'-' && digits(5..7) && digits(8..10),
        _ => {
            date.len() > 10
                && b[4] == b'-'
                && b[7] == b'-'
                && b[10] == b'T'
                && digits(5..7)
                && digits(8..10)
                && date[11..]
                    .chars()
                    .all(|c| c.is_ascii_digit() || matches!(c, ':' | '.' | 'Z' | '+' | '-'))
        }
    }
}

fn core_xml(doc: &Document) -> String {
    let mut out = String::from(XML_HEAD);
    out.push_str(
        "<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" \
         xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">",
    );
    let m = &doc.meta;
    if let Some(t) = m.title.as_deref().filter(|t| !t.is_empty()) {
        let _ = write!(out, "<dc:title>{}</dc:title>", escape(t));
    }
    if !m.authors.is_empty() {
        let _ = write!(
            out,
            "<dc:creator>{}</dc:creator>",
            escape(&m.authors.join("; "))
        );
    }
    if let Some(l) = m.language.as_deref().filter(|l| !l.is_empty()) {
        let _ = write!(out, "<dc:language>{}</dc:language>", escape(l));
    }
    if let Some(d) = m.date.as_deref().map(str::trim).filter(|d| is_w3cdtf(d)) {
        let _ = write!(
            out,
            "<dcterms:created xsi:type=\"dcterms:W3CDTF\">{}</dcterms:created>",
            escape(d)
        );
    }
    out.push_str("</cp:coreProperties>");
    out
}

/// The settings. A document laid out as its source was (one read from a PDF)
/// asks for Word's current layout, which sets lines as the source did; Word
/// lays out a document that does not say in the way of Word 2007.
fn settings_xml(laid_out: bool) -> String {
    let compat = if laid_out {
        "<w:compat><w:compatSetting w:name=\"compatibilityMode\" \
         w:uri=\"http://schemas.microsoft.com/office/word\" w:val=\"15\"/></w:compat>"
    } else {
        ""
    };
    format!(
        "{XML_HEAD}<w:settings xmlns:w=\"{NS_W}\"><w:defaultTabStop w:val=\"720\"/>\
         <w:footnotePr><w:footnote w:id=\"-1\"/><w:footnote w:id=\"0\"/></w:footnotePr>{compat}</w:settings>"
    )
}

// ---------------------------------------------------------------------------
// Styles.

fn heading_style(n: u8) -> String {
    let (size, extra) = match n {
        1 => (40, ""),
        2 => (32, ""),
        3 => (28, ""),
        4 => (24, ""),
        5 => (22, ""),
        _ => (22, "<w:i/>"),
    };
    format!(
        "<w:style w:type=\"paragraph\" w:styleId=\"Heading{n}\"><w:name w:val=\"heading {n}\"/>\
         <w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/>\
         <w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before=\"240\" w:after=\"80\"/>\
         <w:outlineLvl w:val=\"{}\"/></w:pPr><w:rPr><w:b/>{extra}<w:sz w:val=\"{size}\"/>\
         <w:szCs w:val=\"{size}\"/></w:rPr></w:style>",
        n - 1
    )
}

fn styles_xml(doc: &Document) -> String {
    // Text laid out as its source was is kerned, as typesetters kern it.
    let kern = if doc.blocks.iter().any(|b| b.look().is_some()) {
        "<w:kern w:val=\"2\"/>"
    } else {
        ""
    };
    let mut out = format!("{XML_HEAD}<w:styles xmlns:w=\"{NS_W}\"><w:docDefaults><w:rPrDefault><w:rPr>\
         <w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:eastAsia=\"Calibri\" w:cs=\"Calibri\"/>\
         {kern}<w:sz w:val=\"22\"/><w:szCs w:val=\"22\"/>");
    if let Some(l) = doc.meta.language.as_deref().filter(|l| !l.is_empty()) {
        let _ = write!(out, "<w:lang w:val=\"{}\"/>", escape_attr(l));
    }
    out.push_str(
        "</w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"160\" w:line=\"259\" \
         w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults>\
         <w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style>\
         <w:style w:type=\"character\" w:default=\"1\" w:styleId=\"DefaultParagraphFont\">\
         <w:name w:val=\"Default Paragraph Font\"/><w:uiPriority w:val=\"1\"/><w:semiHidden/></w:style>\
         <w:style w:type=\"table\" w:default=\"1\" w:styleId=\"TableNormal\"><w:name w:val=\"Normal Table\"/>\
         <w:uiPriority w:val=\"99\"/><w:semiHidden/><w:tblPr><w:tblInd w:w=\"0\" w:type=\"dxa\"/>\
         <w:tblCellMar><w:top w:w=\"0\" w:type=\"dxa\"/><w:left w:w=\"108\" w:type=\"dxa\"/>\
         <w:bottom w:w=\"0\" w:type=\"dxa\"/><w:right w:w=\"108\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr></w:style>\
         <w:style w:type=\"paragraph\" w:styleId=\"Title\"><w:name w:val=\"Title\"/><w:basedOn w:val=\"Normal\"/>\
         <w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:spacing w:after=\"120\"/></w:pPr>\
         <w:rPr><w:sz w:val=\"56\"/><w:szCs w:val=\"56\"/></w:rPr></w:style>",
    );
    for n in 1..=6 {
        out.push_str(&heading_style(n));
    }
    out.push_str(
        "<w:style w:type=\"paragraph\" w:styleId=\"ListParagraph\"><w:name w:val=\"List Paragraph\"/>\
         <w:basedOn w:val=\"Normal\"/><w:qFormat/><w:pPr><w:ind w:left=\"720\"/><w:contextualSpacing/></w:pPr></w:style>\
         <w:style w:type=\"paragraph\" w:styleId=\"ListContinue\"><w:name w:val=\"List Continue\"/>\
         <w:basedOn w:val=\"Normal\"/><w:pPr><w:ind w:left=\"720\"/></w:pPr></w:style>\
         <w:style w:type=\"paragraph\" w:styleId=\"Quote\"><w:name w:val=\"Quote\"/><w:basedOn w:val=\"Normal\"/>\
         <w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:pBdr><w:left w:val=\"single\" w:sz=\"18\" w:space=\"8\" \
         w:color=\"BFBFBF\"/></w:pBdr><w:ind w:left=\"567\"/></w:pPr><w:rPr><w:i/><w:color w:val=\"404040\"/></w:rPr></w:style>\
         <w:style w:type=\"paragraph\" w:styleId=\"Code\"><w:name w:val=\"Code\"/><w:basedOn w:val=\"Normal\"/>\
         <w:pPr><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F2F2F2\"/><w:spacing w:after=\"160\" w:line=\"240\" \
         w:lineRule=\"auto\"/></w:pPr><w:rPr><w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/>\
         <w:sz w:val=\"20\"/><w:szCs w:val=\"20\"/></w:rPr></w:style>\
         <w:style w:type=\"paragraph\" w:styleId=\"Caption\"><w:name w:val=\"caption\"/><w:basedOn w:val=\"Normal\"/>\
         <w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:after=\"80\"/></w:pPr>\
         <w:rPr><w:i/><w:sz w:val=\"20\"/><w:szCs w:val=\"20\"/></w:rPr></w:style>\
         <w:style w:type=\"paragraph\" w:styleId=\"FootnoteText\"><w:name w:val=\"footnote text\"/>\
         <w:basedOn w:val=\"Normal\"/><w:pPr><w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr>\
         <w:rPr><w:sz w:val=\"20\"/><w:szCs w:val=\"20\"/></w:rPr></w:style>\
         <w:style w:type=\"character\" w:styleId=\"FootnoteReference\"><w:name w:val=\"footnote reference\"/>\
         <w:basedOn w:val=\"DefaultParagraphFont\"/><w:rPr><w:vertAlign w:val=\"superscript\"/></w:rPr></w:style>\
         <w:style w:type=\"character\" w:styleId=\"Hyperlink\"><w:name w:val=\"Hyperlink\"/>\
         <w:basedOn w:val=\"DefaultParagraphFont\"/><w:rPr><w:color w:val=\"0563C1\"/><w:u w:val=\"single\"/></w:rPr></w:style>\
         <w:style w:type=\"table\" w:styleId=\"TableGrid\"><w:name w:val=\"Table Grid\"/><w:basedOn w:val=\"TableNormal\"/>\
         <w:tblPr><w:tblBorders><w:top w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/>\
         <w:left w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/>\
         <w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/>\
         <w:right w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/>\
         <w:insideH w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/>\
         <w:insideV w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/></w:tblBorders></w:tblPr></w:style>\
         </w:styles>",
    );
    out
}

// ---------------------------------------------------------------------------
// The writer.

/// Where a block is being written.
#[derive(Clone, Copy, Default)]
struct Ctx {
    /// Paragraphs get the Quote style.
    quote: bool,
    /// Paragraphs get the footnote text style.
    note: bool,
    /// The alignment that a paragraph without its own takes from its cell.
    align: Align,
    /// The nesting level of the list that is being written.
    level: u8,
}

struct Rel {
    id: String,
    ty: &'static str,
    target: String,
    external: bool,
}

struct ListNum {
    ordered: Option<Ordered>,
    level: u8,
    /// The bullet the source drew, for a bulleted list.
    bullet: Option<char>,
}

struct DocxWriter<'a> {
    media: &'a Media,
    page: PageSetup,
    /// The relationships of the document and of the footnotes.
    rels: [Vec<Rel>; 2],
    /// Which of them is being written to.
    part: usize,
    images: Vec<(String, Vec<u8>)>,
    image_files: HashMap<MediaId, Option<usize>>,
    image_rels: HashMap<(usize, usize), String>,
    link_rels: HashMap<(usize, String), String>,
    notes: Vec<String>,
    in_note: bool,
    /// How many table cells deep the writing is: columns change only outside.
    cell_depth: usize,
    lists: Vec<ListNum>,
    next_bookmark: u32,
    next_picture: u32,
    ext_used: [bool; 3],
    /// The look of the span being written.
    run_look: Option<RunLook>,
    /// The fonts the spans name, for the font table.
    fonts: Vec<(String, FontKind)>,
    /// The columns of the part of the page being written: how many, and the gap.
    cols: (u8, f32),
    /// Whether any part of the document is set in columns.
    cols_used: bool,
    /// The header and footer: the references a section makes to them, whether
    /// the first page has none, and how far they are from the page's edges.
    running: Option<(String, bool, f32, f32, u32)>,
    /// The names of the header and footer parts.
    running_parts: Vec<String>,
    /// Whether the first section has been written.
    sections: std::cell::Cell<u32>,
    /// Whether a float's text is being written, inside which another float
    /// is written where it is.
    in_float: bool,
}

/// The run properties of a header's or footer's line.
fn running_rpr(line: &RunningLine) -> String {
    let mut rpr = String::from("<w:rPr>");
    if let Some(f) = line.look.as_ref().and_then(|l| l.font.as_deref()) {
        let f = escape_attr(f);
        let _ = write!(
            rpr,
            "<w:rFonts w:ascii=\"{f}\" w:hAnsi=\"{f}\" w:eastAsia=\"{f}\" w:cs=\"{f}\"/>"
        );
    }
    if line.style.contains(Style::BOLD) {
        rpr.push_str("<w:b/>");
    }
    if line.style.contains(Style::ITALIC) {
        rpr.push_str("<w:i/>");
    }
    if let Some(c) = line.look.as_ref().and_then(|l| l.color) {
        let _ = write!(rpr, "<w:color w:val=\"{}\"/>", hex(c));
    }
    if let Some(size) = line.look.as_ref().and_then(|l| l.size_pt) {
        let half = (f64::from(size) * 2.0).round();
        if half.is_finite() {
            let half = half.clamp(2.0, 3276.0) as i64;
            let _ = write!(rpr, "<w:sz w:val=\"{half}\"/><w:szCs w:val=\"{half}\"/>");
        }
    }
    rpr.push_str("</w:rPr>");
    rpr
}

/// Most tab stops written for one paragraph.
const MAX_TABS: usize = 32;
/// Most columns a part of a page is set in.
const MAX_COLUMNS: u8 = 6;
/// Most fonts the font table names.
const MAX_FONTS: usize = 256;

fn twips(pt: f32) -> i64 {
    let t = f64::from(pt) * 20.0;
    if t.is_finite() {
        t.round().clamp(-1e9, 1e9) as i64
    } else {
        0
    }
}

fn hex(c: Rgb) -> String {
    format!("{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

/// A border on `side`, its width in eighths of a point as Word takes it, and
/// `space` points from the text.
fn border_xml(side: &str, b: &Border, space: u8) -> String {
    let sz = (f64::from(b.width_pt) * 8.0).round();
    let sz = if sz.is_finite() {
        sz.clamp(2.0, 96.0) as i64
    } else {
        4
    };
    format!(
        "<w:{side} w:val=\"single\" w:sz=\"{sz}\" w:space=\"{space}\" w:color=\"{}\"/>",
        hex(b.color)
    )
}

fn jc(align: Align) -> &'static str {
    match align {
        Align::Left => "",
        Align::Center => "<w:jc w:val=\"center\"/>",
        Align::Right => "<w:jc w:val=\"right\"/>",
        Align::Justify => "<w:jc w:val=\"both\"/>",
    }
}

fn bookmark_name(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()) {
        s.insert(0, '_');
        s.truncate(40);
    }
    s
}

fn emu(pt: f32) -> i64 {
    ((f64::from(pt) * 12700.0).round() as i64).clamp(1, 2_000_000_000)
}

/// A place on the page in EMUs, which may be off it.
fn pos_emu(pt: f32) -> i64 {
    let v = f64::from(pt) * 12700.0;
    if v.is_finite() {
        (v.round() as i64).clamp(-2_000_000_000, 2_000_000_000)
    } else {
        0
    }
}

/// Where the last paragraph written starts: the last start tag of one that
/// is not inside a text box.
fn last_paragraph(out: &str) -> usize {
    let mut end = out.len();
    loop {
        let Some(start) = out[..end].rfind("<w:p>") else {
            return 0;
        };
        let after = &out[start..];
        if after.matches("</w:txbxContent>").count() <= after.matches("<w:txbxContent>").count() {
            return start;
        }
        // Inside a text box: look before the box.
        end = out[..start].rfind("<w:txbxContent>").unwrap_or(0);
    }
}

impl<'a> DocxWriter<'a> {
    fn new(media: &'a Media, page: PageSetup) -> Self {
        DocxWriter {
            media,
            page,
            rels: [Vec::new(), Vec::new()],
            part: 0,
            images: Vec::new(),
            image_files: HashMap::new(),
            image_rels: HashMap::new(),
            link_rels: HashMap::new(),
            notes: Vec::new(),
            in_note: false,
            cell_depth: 0,
            lists: Vec::new(),
            next_bookmark: 1,
            next_picture: 1,
            ext_used: [false; 3],
            run_look: None,
            fonts: Vec::new(),
            cols: (1, 0.0),
            cols_used: false,
            running: None,
            running_parts: Vec::new(),
            sections: std::cell::Cell::new(0),
            in_float: false,
        }
    }

    fn namespaces(&self) -> String {
        format!(
            "xmlns:w=\"{NS_W}\" xmlns:r=\"{NS_R}\" \
             xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" \
             xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
             xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\" \
             xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\" \
             xmlns:wps=\"http://schemas.microsoft.com/office/word/2010/wordprocessingShape\""
        )
    }

    fn content_types(&self) -> String {
        let mut out = format!(
            "{XML_HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
             <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
             <Default Extension=\"xml\" ContentType=\"application/xml\"/>"
        );
        for (used, ext, mime) in [
            (self.ext_used[0], "png", "image/png"),
            (self.ext_used[1], "jpg", "image/jpeg"),
            (self.ext_used[2], "gif", "image/gif"),
        ] {
            if used {
                let _ = write!(out, "<Default Extension=\"{ext}\" ContentType=\"{mime}\"/>");
            }
        }
        let wml = "application/vnd.openxmlformats-officedocument.wordprocessingml";
        for (part, ty) in [
            ("/word/document.xml", "document.main"),
            ("/word/styles.xml", "styles"),
            ("/word/numbering.xml", "numbering"),
            ("/word/settings.xml", "settings"),
            ("/word/footnotes.xml", "footnotes"),
            ("/word/fontTable.xml", "fontTable"),
        ] {
            if part == "/word/fontTable.xml" && self.fonts.is_empty() {
                continue;
            }
            let _ = write!(
                out,
                "<Override PartName=\"{part}\" ContentType=\"{wml}.{ty}+xml\"/>"
            );
        }
        for name in &self.running_parts {
            let ty = if name.starts_with("header") {
                "header"
            } else {
                "footer"
            };
            let _ = write!(
                out,
                "<Override PartName=\"/word/{name}\" ContentType=\"{wml}.{ty}+xml\"/>"
            );
        }
        out.push_str(
            "<Override PartName=\"/docProps/core.xml\" \
             ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/></Types>",
        );
        out
    }

    fn rels_xml(&self, part: usize, fixed: &[(&str, &str, &str)]) -> String {
        let mut out = format!("{XML_HEAD}<Relationships xmlns=\"{NS_PKG_RELS}\">");
        for (id, ty, target) in fixed {
            let _ = write!(
                out,
                "<Relationship Id=\"{id}\" Type=\"{REL_TYPE}/{ty}\" Target=\"{target}\"/>"
            );
        }
        for r in &self.rels[part] {
            let _ = write!(
                out,
                "<Relationship Id=\"{}\" Type=\"{REL_TYPE}/{}\" Target=\"{}\"",
                r.id,
                r.ty,
                escape_attr(&r.target)
            );
            if r.external {
                out.push_str(" TargetMode=\"External\"");
            }
            out.push_str("/>");
        }
        out.push_str("</Relationships>");
        out
    }

    fn add_rel(&mut self, ty: &'static str, target: String, external: bool) -> String {
        let fixed = if self.part == 0 {
            DOC_PART_RELS.len()
        } else {
            0
        };
        let id = format!("rId{}", fixed + self.rels[self.part].len() + 1);
        self.rels[self.part].push(Rel {
            id: id.clone(),
            ty,
            target,
            external,
        });
        id
    }

    fn section(&self, out: &mut String) {
        out.push_str(&self.sect_pr());
    }

    /// The section properties of the part of the page being written.
    fn sect_pr(&self) -> String {
        let p = &self.page;
        // Word takes pages and margins of at most 22 inches.
        let twips = |pt: f32| ((f64::from(pt) * 20.0).round() as i64).clamp(0, 31_680);
        let orient = if p.width_pt > p.height_pt {
            " w:orient=\"landscape\""
        } else {
            ""
        };
        let kind = if self.cols_used {
            "<w:type w:val=\"continuous\"/>"
        } else {
            ""
        };
        // Every section refers to the header and footer; only the first has a
        // first page of its own.
        let first = self.sections.get() == 0;
        self.sections.set(self.sections.get().saturating_add(1));
        let (refs, title_pg, header, footer, numbers) = match &self.running {
            Some((refs, plain, h, f, n)) => (
                refs.as_str(),
                if *plain && first { "<w:titlePg/>" } else { "" },
                twips(*h),
                twips(*f),
                if *n != 1 && first {
                    format!("<w:pgNumType w:start=\"{n}\"/>")
                } else {
                    String::new()
                },
            ),
            None => ("", "", 720, 720, String::new()),
        };
        let cols = if self.cols.0 > 1 {
            format!(
                "<w:cols w:num=\"{}\" w:space=\"{}\"/>",
                self.cols.0,
                twips(self.cols.1).min(31_680)
            )
        } else if self.cols_used {
            "<w:cols w:space=\"720\"/>".to_owned()
        } else {
            String::new()
        };
        format!(
            "<w:sectPr>{refs}{kind}<w:pgSz w:w=\"{}\" w:h=\"{}\"{orient}/><w:pgMar w:top=\"{}\" w:right=\"{}\" \
             w:bottom=\"{}\" w:left=\"{}\" w:header=\"{header}\" w:footer=\"{footer}\" w:gutter=\"0\"/>{numbers}{cols}{title_pg}</w:sectPr>",
            twips(p.width_pt),
            twips(p.height_pt),
            twips(p.margins_pt[0]),
            twips(p.margins_pt[1]),
            twips(p.margins_pt[2]),
            twips(p.margins_pt[3]),
        )
    }

    /// A header's or footer's part: each line with tab stops at the middle
    /// and the right of the text, and the page number as a field.
    fn running_xml(&self, root: &str, lines: &[RunningLine]) -> String {
        let width = self.text_width_twips().min(31_680);
        let mut out = format!("{XML_HEAD}<w:{root} xmlns:w=\"{NS_W}\" xmlns:r=\"{NS_R}\">");
        if lines.is_empty() {
            out.push_str("<w:p/>");
        }
        for line in lines {
            let _ = write!(
                out,
                "<w:p><w:pPr><w:tabs><w:tab w:val=\"center\" w:pos=\"{}\"/><w:tab w:val=\"right\" \
                 w:pos=\"{width}\"/></w:tabs><w:spacing w:before=\"0\" w:after=\"0\"/></w:pPr>",
                width / 2
            );
            let rpr = running_rpr(line);
            let bits = |bits: &[RunningBit], out: &mut String| {
                for b in bits {
                    match b {
                        RunningBit::Text(t) => {
                            let _ = write!(
                                out,
                                "<w:r>{rpr}<w:t xml:space=\"preserve\">{}</w:t></w:r>",
                                escape(t)
                            );
                        }
                        RunningBit::PageNumber => {
                            let _ = write!(
                                out,
                                "<w:fldSimple w:instr=\" PAGE \"><w:r>{rpr}<w:t>1</w:t></w:r></w:fldSimple>"
                            );
                        }
                    }
                }
            };
            let tab = format!("<w:r>{rpr}<w:tab/></w:r>");
            bits(&line.left, &mut out);
            if !line.center.is_empty() || !line.right.is_empty() {
                out.push_str(&tab);
                bits(&line.center, &mut out);
            }
            if !line.right.is_empty() {
                out.push_str(&tab);
                bits(&line.right, &mut out);
            }
            out.push_str("</w:p>");
        }
        let _ = write!(out, "</w:{root}>");
        out
    }

    fn text_width_twips(&self) -> i64 {
        let w = self.page.width_pt - self.page.margins_pt[1] - self.page.margins_pt[3];
        ((f64::from(w) * 20.0).round() as i64).max(720)
    }

    // -- numbering and footnotes parts ------------------------------------

    fn numbering_xml(&self) -> String {
        let mut out = format!("{XML_HEAD}<w:numbering xmlns:w=\"{NS_W}\">");
        // 0 bullets, 1 decimal, then the other counting styles that are used.
        let mut abstracts: Vec<(u32, &str)> = vec![(0, "bullet"), (1, "decimal")];
        let extra = [
            (2, "lowerLetter", NumStyle::LowerAlpha),
            (3, "upperLetter", NumStyle::UpperAlpha),
            (4, "lowerRoman", NumStyle::LowerRoman),
            (5, "upperRoman", NumStyle::UpperRoman),
        ];
        for (id, fmt, style) in extra {
            if self
                .lists
                .iter()
                .any(|l| l.ordered.is_some_and(|o| o.style == style))
            {
                abstracts.push((id, fmt));
            }
        }
        for (id, fmt) in abstracts {
            let _ = write!(
                out,
                "<w:abstractNum w:abstractNumId=\"{id}\"><w:multiLevelType w:val=\"hybridMultilevel\"/>"
            );
            for lvl in 0..9u32 {
                let left = 720 * (lvl + 1);
                if fmt == "bullet" {
                    let ch = ["\u{2022}", "o", "\u{25AA}"][(lvl % 3) as usize];
                    let _ = write!(
                        out,
                        "<w:lvl w:ilvl=\"{lvl}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"bullet\"/>\
                         <w:lvlText w:val=\"{ch}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{left}\" \
                         w:hanging=\"360\"/></w:pPr></w:lvl>"
                    );
                } else {
                    let _ = write!(
                        out,
                        "<w:lvl w:ilvl=\"{lvl}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{fmt}\"/>\
                         <w:lvlText w:val=\"%{}.\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{left}\" \
                         w:hanging=\"360\"/></w:pPr></w:lvl>",
                        lvl + 1
                    );
                }
            }
            out.push_str("</w:abstractNum>");
        }
        for (i, l) in self.lists.iter().enumerate() {
            let abstract_id = match l.ordered.map(|o| o.style) {
                None => 0,
                Some(NumStyle::Decimal) => 1,
                Some(NumStyle::LowerAlpha) => 2,
                Some(NumStyle::UpperAlpha) => 3,
                Some(NumStyle::LowerRoman) => 4,
                Some(NumStyle::UpperRoman) => 5,
            };
            let _ = write!(
                out,
                "<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"{abstract_id}\"/>",
                i + 1
            );
            if let Some(o) = l.ordered {
                let _ = write!(
                    out,
                    "<w:lvlOverride w:ilvl=\"{}\"><w:startOverride w:val=\"{}\"/></w:lvlOverride>",
                    l.level, o.start
                );
            } else if let Some(c) = l.bullet {
                let left = 720 * (u32::from(l.level) + 1);
                let mut buf = [0u8; 4];
                let _ = write!(
                    out,
                    "<w:lvlOverride w:ilvl=\"{lvl}\"><w:lvl w:ilvl=\"{lvl}\"><w:start w:val=\"1\"/>\
                     <w:numFmt w:val=\"bullet\"/><w:lvlText w:val=\"{}\"/><w:lvlJc w:val=\"left\"/>\
                     <w:pPr><w:ind w:left=\"{left}\" w:hanging=\"360\"/></w:pPr></w:lvl></w:lvlOverride>",
                    escape_attr(c.encode_utf8(&mut buf)),
                    lvl = l.level
                );
            }
            out.push_str("</w:num>");
        }
        out.push_str("</w:numbering>");
        out
    }

    /// The fonts the document names, with their kind, so that Word picks a
    /// like one where a font is missing.
    fn font_table_xml(&self) -> String {
        let mut out = format!("{XML_HEAD}<w:fonts xmlns:w=\"{NS_W}\">");
        for (name, kind) in &self.fonts {
            let (family, pitch) = match kind {
                FontKind::Serif => ("roman", "variable"),
                FontKind::Sans => ("swiss", "variable"),
                FontKind::Mono => ("modern", "fixed"),
                FontKind::Unknown => ("auto", "variable"),
            };
            let _ = write!(
                out,
                "<w:font w:name=\"{}\"><w:family w:val=\"{family}\"/><w:pitch w:val=\"{pitch}\"/></w:font>",
                escape_attr(name)
            );
        }
        out.push_str("</w:fonts>");
        out
    }

    fn footnotes_xml(&self) -> String {
        let mut out = format!(
            "{XML_HEAD}<w:footnotes {}>\
             <w:footnote w:type=\"separator\" w:id=\"-1\"><w:p><w:pPr><w:spacing w:after=\"0\" w:line=\"240\" \
             w:lineRule=\"auto\"/></w:pPr><w:r><w:separator/></w:r></w:p></w:footnote>\
             <w:footnote w:type=\"continuationSeparator\" w:id=\"0\"><w:p><w:pPr><w:spacing w:after=\"0\" \
             w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>",
            self.namespaces()
        );
        for (i, note) in self.notes.iter().enumerate() {
            let _ = write!(out, "<w:footnote w:id=\"{}\">{note}</w:footnote>", i + 1);
        }
        out.push_str("</w:footnotes>");
        out
    }

    // -- blocks -----------------------------------------------------------

    fn blocks(&mut self, blocks: &[Block], ctx: &Ctx, out: &mut String) {
        for block in blocks {
            self.block(block, ctx, out);
        }
    }

    /// A paragraph's properties, in the order the schema has them.
    fn ppr(
        style: Option<&str>,
        keep_next: bool,
        num: Option<(usize, u8)>,
        align: Align,
        look: Option<&BlockLook>,
    ) -> String {
        let mut s = String::new();
        if let Some(st) = style {
            let _ = write!(s, "<w:pStyle w:val=\"{st}\"/>");
        }
        if keep_next {
            s.push_str("<w:keepNext/>");
        }
        if look.is_some_and(|l| l.page_break_before) {
            s.push_str("<w:pageBreakBefore/>");
        }
        if look.is_some() {
            // The source already kept its lines together where it wanted.
            s.push_str("<w:widowControl w:val=\"0\"/>");
        }
        if let Some((id, lvl)) = num {
            let _ = write!(
                s,
                "<w:numPr><w:ilvl w:val=\"{lvl}\"/><w:numId w:val=\"{id}\"/></w:numPr>"
            );
        }
        if let Some(l) = look {
            if l.border_top.is_some() || l.border_bottom.is_some() {
                s.push_str("<w:pBdr>");
                if let Some(b) = &l.border_top {
                    s.push_str(&border_xml(
                        "top",
                        b,
                        b.space_pt.clamp(0.0, 31.0).round() as u8,
                    ));
                }
                if let Some(b) = &l.border_bottom {
                    s.push_str(&border_xml(
                        "bottom",
                        b,
                        b.space_pt.clamp(0.0, 31.0).round() as u8,
                    ));
                }
                s.push_str("</w:pBdr>");
            }
            if let Some(c) = l.shade {
                let _ = write!(
                    s,
                    "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{}\"/>",
                    hex(c)
                );
            }
            if !l.tabs.is_empty() {
                s.push_str("<w:tabs>");
                for t in l.tabs.iter().take(MAX_TABS) {
                    let val = match t.align {
                        Align::Center => "center",
                        Align::Right => "right",
                        _ => "left",
                    };
                    let leader = match t.leader {
                        crate::model::TabLeader::None => "",
                        crate::model::TabLeader::Line => " w:leader=\"underscore\"",
                        crate::model::TabLeader::Middle => "",
                        crate::model::TabLeader::Dots => " w:leader=\"dot\"",
                    };
                    let _ = write!(
                        s,
                        "<w:tab w:val=\"{val}\"{leader} w:pos=\"{}\"/>",
                        twips(t.pos_pt).clamp(0, 31_680)
                    );
                }
                s.push_str("</w:tabs>");
            }
            let mut spacing = String::new();
            if let Some(v) = l.space_before_pt {
                let _ = write!(spacing, " w:before=\"{}\"", twips(v).clamp(0, 31_680));
            }
            if let Some(v) = l.space_after_pt {
                let _ = write!(spacing, " w:after=\"{}\"", twips(v).clamp(0, 31_680));
            }
            if let Some(v) = l.line_pt {
                let _ = write!(
                    spacing,
                    " w:line=\"{}\" w:lineRule=\"exact\"",
                    twips(v).clamp(20, 31_680)
                );
            } else if let Some(m) = l.line_times.filter(|m| m.is_finite()) {
                let _ = write!(
                    spacing,
                    " w:line=\"{}\" w:lineRule=\"auto\"",
                    (f64::from(m) * 240.0).round().clamp(24.0, 2400.0) as i64
                );
            }
            if !spacing.is_empty() {
                let _ = write!(s, "<w:spacing{spacing}/>");
            }
            let mut ind = String::new();
            if let Some(v) = l.indent_left_pt {
                let _ = write!(ind, " w:left=\"{}\"", twips(v).clamp(-31_680, 31_680));
            }
            if let Some(v) = l.indent_right_pt {
                let _ = write!(ind, " w:right=\"{}\"", twips(v).clamp(-31_680, 31_680));
            }
            match l.first_line_pt {
                Some(v) if v < 0.0 => {
                    let _ = write!(ind, " w:hanging=\"{}\"", twips(-v).clamp(0, 31_680));
                }
                Some(v) => {
                    let _ = write!(ind, " w:firstLine=\"{}\"", twips(v).clamp(0, 31_680));
                }
                None => {}
            }
            if !ind.is_empty() {
                let _ = write!(s, "<w:ind{ind}/>");
            }
            if num.is_some() {
                // The list style keeps no space between its items; the source's
                // spacing is what counts.
                s.push_str("<w:contextualSpacing w:val=\"0\"/>");
            }
        }
        s.push_str(jc(align));
        if s.is_empty() {
            s
        } else {
            format!("<w:pPr>{s}</w:pPr>")
        }
    }

    fn block(&mut self, block: &Block, ctx: &Ctx, out: &mut String) {
        match block {
            Block::Heading { level, content, id } => {
                self.heading(*level, content, id.as_deref(), None, out);
            }
            Block::Paragraph { content, align } => self.paragraph(content, *align, ctx, None, out),
            Block::List { ordered, items } => self.list(*ordered, items, ctx, out),
            Block::Table(table) => self.table(table, ctx, out),
            Block::Quote(inner) => {
                let inner_ctx = Ctx {
                    quote: true,
                    ..*ctx
                };
                self.blocks(inner, &inner_ctx, out);
            }
            Block::Code { text, .. } => {
                let _ = write!(
                    out,
                    "<w:p>{}",
                    Self::ppr(Some("Code"), false, None, Align::Left, None)
                );
                out.push_str("<w:r>");
                self.text_parts(text, out);
                out.push_str("</w:r></w:p>");
            }
            Block::Rule => {
                out.push_str(
                    "<w:p><w:pPr><w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"1\" \
                     w:color=\"808080\"/></w:pBdr></w:pPr></w:p>",
                );
            }
            Block::PageBreak => out.push_str("<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>"),
            Block::Styled { look, block } => {
                if let Some(cols) = look
                    .columns
                    .filter(|_| self.cell_depth == 0 && !self.in_note && !self.in_float)
                {
                    self.switch_columns(cols, out);
                }
                match block.plain() {
                    Block::Heading { level, content, id } => {
                        self.heading(*level, content, id.as_deref(), Some(look), out);
                    }
                    Block::Paragraph { content, align } => {
                        self.paragraph(content, *align, ctx, Some(look), out);
                    }
                    Block::Table(table) => {
                        if look.page_break_before {
                            out.push_str("<w:p><w:pPr><w:spacing w:before=\"0\" w:after=\"0\" w:line=\"20\" w:lineRule=\"exact\"/></w:pPr><w:r><w:br w:type=\"page\"/></w:r></w:p>");
                        }
                        self.table(table, ctx, out);
                    }
                    other => self.block(other, ctx, out),
                }
            }
        }
    }

    fn heading(
        &mut self,
        level: u8,
        content: &[Inline],
        id: Option<&str>,
        look: Option<&BlockLook>,
        out: &mut String,
    ) {
        let style = if look.is_some_and(|l| l.title) {
            "Title".to_owned()
        } else {
            format!("Heading{}", level.clamp(1, 6))
        };
        let align = look.and_then(|l| l.align).unwrap_or(Align::Left);
        let _ = write!(
            out,
            "<w:p>{}",
            Self::ppr(Some(&style), false, None, align, look)
        );
        if look.is_some_and(|l| l.column_break_before) {
            out.push_str("<w:r><w:br w:type=\"column\"/></w:r>");
        }
        let bookmark = id.filter(|i| !i.is_empty()).map(|i| {
            let n = self.next_bookmark;
            self.next_bookmark += 1;
            (n, bookmark_name(i))
        });
        if let Some((n, name)) = &bookmark {
            let _ = write!(
                out,
                "<w:bookmarkStart w:id=\"{n}\" w:name=\"{}\"/>",
                escape_attr(name)
            );
        }
        self.inlines(content, Style::empty(), false, out);
        if let Some((n, _)) = &bookmark {
            let _ = write!(out, "<w:bookmarkEnd w:id=\"{n}\"/>");
        }
        out.push_str("</w:p>");
    }

    fn paragraph(
        &mut self,
        content: &[Inline],
        align: Align,
        ctx: &Ctx,
        look: Option<&BlockLook>,
        out: &mut String,
    ) {
        let style = if ctx.note {
            Some("FootnoteText")
        } else if ctx.quote {
            Some("Quote")
        } else {
            None
        };
        let align = look.and_then(|l| l.align).unwrap_or(align);
        let align = if align == Align::Left {
            ctx.align
        } else {
            align
        };
        let _ = write!(out, "<w:p>{}", Self::ppr(style, false, None, align, look));
        if look.is_some_and(|l| l.column_break_before) {
            out.push_str("<w:r><w:br w:type=\"column\"/></w:r>");
        }
        self.inlines(content, Style::empty(), false, out);
        out.push_str("</w:p>");
    }

    /// Ends the part of the page set in the current columns and starts one
    /// set in `cols`: the section break goes in the last paragraph written.
    fn switch_columns(&mut self, cols: (u8, f32), out: &mut String) {
        let cols = (cols.0.clamp(1, MAX_COLUMNS), cols.1.max(0.0));
        if cols == self.cols {
            return;
        }
        if out.is_empty() {
            self.cols = cols;
            return;
        }
        if !out.ends_with("</w:p>") {
            out.push_str("<w:p><w:pPr><w:spacing w:before=\"0\" w:after=\"0\" w:line=\"20\" w:lineRule=\"exact\"/></w:pPr></w:p>");
        }
        let sect = self.sect_pr();
        let start = last_paragraph(out);
        let head = start + "<w:p>".len();
        if out[head..].starts_with("<w:pPr>") {
            if let Some(end) = out[head..].find("</w:pPr>") {
                out.insert_str(head + end, &sect);
            }
        } else {
            out.insert_str(head, &format!("<w:pPr>{sect}</w:pPr>"));
        }
        self.cols = cols;
        self.cols_used = true;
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
            .filter(|c| !c.is_control() && ordered.is_none());
        self.lists.push(ListNum {
            ordered,
            level,
            bullet,
        });
        let num_id = self.lists.len();
        let item_ctx = Ctx {
            level: level + 1,
            ..*ctx
        };
        for item in items {
            let mut rest = item.as_slice();
            // A part of the page in other columns may start at an item.
            let cols = item.first().and_then(Block::look).and_then(|l| l.columns);
            if let Some(cols) =
                cols.filter(|_| self.cell_depth == 0 && !self.in_note && !self.in_float)
            {
                self.switch_columns(cols, out);
            }
            match item.first().map(|b| (b.look(), b.plain())) {
                Some((look, Block::Paragraph { content, align })) => {
                    let ppr = Self::ppr(
                        Some("ListParagraph"),
                        false,
                        Some((num_id, level)),
                        *align,
                        look,
                    );
                    let _ = write!(out, "<w:p>{ppr}");
                    self.inlines(content, Style::empty(), false, out);
                    out.push_str("</w:p>");
                    rest = &item[1..];
                }
                _ => {
                    let ppr = Self::ppr(
                        Some("ListParagraph"),
                        false,
                        Some((num_id, level)),
                        Align::Left,
                        None,
                    );
                    let _ = write!(out, "<w:p>{ppr}</w:p>");
                }
            }
            for block in rest {
                match (block.look(), block.plain()) {
                    (look, Block::Paragraph { content, align }) => {
                        let ppr = Self::ppr(Some("ListContinue"), false, None, *align, look);
                        let _ = write!(out, "<w:p>{ppr}");
                        self.inlines(content, Style::empty(), false, out);
                        out.push_str("</w:p>");
                    }
                    _ => self.block(block, &item_ctx, out),
                }
            }
        }
    }

    // -- tables -----------------------------------------------------------

    fn table(&mut self, table: &Table, ctx: &Ctx, out: &mut String) {
        if out.ends_with("</w:tbl>") {
            // Two tables need a paragraph between them, or Word makes them
            // one. A table laid out as on a page takes one a point high.
            if table.look.is_some() {
                out.push_str("<w:p><w:pPr><w:spacing w:before=\"0\" w:after=\"0\" w:line=\"20\" w:lineRule=\"exact\"/></w:pPr></w:p>");
            } else {
                out.push_str("<w:p/>");
            }
        }
        if !table.caption.is_empty() {
            let _ = write!(
                out,
                "<w:p>{}",
                Self::ppr(Some("Caption"), true, None, Align::Left, None)
            );
            self.inlines(&table.caption, Style::empty(), false, out);
            out.push_str("</w:p>");
        }
        if table.rows.is_empty() {
            // Word reads a table with no row as damaged.
            return;
        }
        let plan = layout(&table.rows);
        let ncols = plan.iter().map(|r| r.width).max().unwrap_or(0).max(1);
        let look = table.look.as_deref();
        let total = look
            .and_then(|l| l.width_pt)
            .map(twips)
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
        match look {
            Some(l) => {
                let _ = write!(out, "<w:tbl><w:tblPr><w:tblW w:w=\"{total}\" w:type=\"dxa\"/>");
                if let Some(ind) = l.indent_pt {
                    let _ = write!(
                        out,
                        "<w:tblInd w:w=\"{}\" w:type=\"dxa\"/>",
                        twips(ind).clamp(-31_680, 31_680)
                    );
                }
                out.push_str("<w:tblLayout w:type=\"fixed\"/>");
                if let Some(pad) = l.cell_pad_pt {
                    let p = twips(pad).clamp(0, 1440);
                    let _ = write!(
                        out,
                        "<w:tblCellMar><w:left w:w=\"{p}\" w:type=\"dxa\"/><w:right w:w=\"{p}\" w:type=\"dxa\"/></w:tblCellMar>"
                    );
                }
                out.push_str("</w:tblPr><w:tblGrid>");
            }
            None => out.push_str("<w:tbl><w:tblPr><w:tblStyle w:val=\"TableGrid\"/><w:tblW w:w=\"5000\" w:type=\"pct\"/></w:tblPr><w:tblGrid>"),
        }
        for w in &widths {
            let _ = write!(out, "<w:gridCol w:w=\"{w}\"/>");
        }
        out.push_str("</w:tblGrid>");
        // The cell of the model that each merge from above started at, by
        // grid column, for the look of the cells it covers.
        let mut origin: HashMap<usize, (usize, usize)> = HashMap::new();
        for (r, row) in plan.iter().enumerate() {
            out.push_str("<w:tr>");
            let height = look
                .and_then(|l| l.row_heights_pt.get(r))
                .map(|h| twips(*h))
                .filter(|h| *h > 0);
            if r < table.head_rows || height.is_some() {
                out.push_str("<w:trPr>");
                if let Some(h) = height {
                    let _ = write!(
                        out,
                        "<w:trHeight w:val=\"{}\" w:hRule=\"atLeast\"/>",
                        h.min(31_680)
                    );
                }
                if r < table.head_rows {
                    out.push_str("<w:tblHeader/>");
                }
                out.push_str("</w:trPr>");
            }
            let mut col = 0usize;
            for placed in &row.cells {
                let (span, merge) = match placed {
                    Placed::Cell(i) => (
                        table.rows[r][*i].col_span.clamp(1, 63) as usize,
                        table.rows[r][*i].row_span > 1,
                    ),
                    Placed::Cont(span) => (*span, false),
                    Placed::Pad => (1, false),
                };
                let w: i64 = widths[col.min(ncols - 1)..(col + span).min(ncols)]
                    .iter()
                    .sum();
                let _ = write!(out, "<w:tc><w:tcPr><w:tcW w:w=\"{w}\" w:type=\"dxa\"/>");
                if span > 1 {
                    let _ = write!(out, "<w:gridSpan w:val=\"{span}\"/>");
                }
                match placed {
                    Placed::Cell(_) if merge => out.push_str("<w:vMerge w:val=\"restart\"/>"),
                    Placed::Cont(_) => out.push_str("<w:vMerge/>"),
                    _ => {}
                }
                let source = match placed {
                    Placed::Cell(i) => {
                        origin.insert(col, (r, *i));
                        Some((r, *i))
                    }
                    Placed::Cont(_) => origin.get(&col).copied(),
                    Placed::Pad => None,
                };
                if let Some(l) = look {
                    let cell = source
                        .and_then(|(r, i)| l.cells.get(r).and_then(|c| c.get(i)))
                        .copied()
                        .unwrap_or_default();
                    out.push_str(&cell_look_xml(&cell));
                }
                out.push_str("</w:tcPr>");
                match placed {
                    Placed::Cell(i) => self.cell(&table.rows[r][*i], ctx, out),
                    _ => out.push_str("<w:p/>"),
                }
                out.push_str("</w:tc>");
                col += span;
            }
            out.push_str("</w:tr>");
        }
        out.push_str("</w:tbl>");
    }

    fn cell(&mut self, cell: &Cell, ctx: &Ctx, out: &mut String) {
        let start = out.len();
        let cell_ctx = Ctx {
            align: cell.align,
            level: 0,
            quote: ctx.quote,
            note: ctx.note,
        };
        self.cell_depth += 1;
        self.blocks(&cell.blocks, &cell_ctx, out);
        self.cell_depth -= 1;
        if out.len() == start || !(out.ends_with("</w:p>") || out.ends_with("<w:p/>")) {
            out.push_str("<w:p/>");
        }
    }

    // -- inlines ----------------------------------------------------------

    /// Writes text, turning tabs and newlines into their elements. The caller
    /// has opened the run.
    fn text_parts(&self, text: &str, out: &mut String) {
        let mut first = true;
        for line in text.split('\n') {
            if !first {
                out.push_str("<w:br/>");
            }
            first = false;
            let mut tabs = true;
            for piece in line.split('\t') {
                if !tabs {
                    out.push_str("<w:tab/>");
                }
                tabs = false;
                if !piece.is_empty() {
                    let _ = write!(out, "<w:t xml:space=\"preserve\">{}</w:t>", escape(piece));
                }
            }
        }
    }

    fn inlines(&mut self, inlines: &[Inline], extra: Style, in_link: bool, out: &mut String) {
        for inline in inlines {
            match inline {
                Inline::Text { text, style } => {
                    let style = *style | extra;
                    let look = self.run_look.as_ref();
                    let mut rpr = String::new();
                    if in_link {
                        rpr.push_str("<w:rStyle w:val=\"Hyperlink\"/>");
                    }
                    if let Some(font) = look.and_then(|l| l.font.as_deref()) {
                        let f = escape_attr(font);
                        let _ = write!(
                            rpr,
                            "<w:rFonts w:ascii=\"{f}\" w:hAnsi=\"{f}\" w:eastAsia=\"{f}\" w:cs=\"{f}\"/>"
                        );
                    } else if style.contains(Style::CODE) {
                        rpr.push_str("<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/>");
                    }
                    // A span's look is the whole look: a heading's bold or a
                    // link's underline is not added to it.
                    if style.contains(Style::BOLD) {
                        rpr.push_str("<w:b/>");
                    } else if look.is_some() {
                        rpr.push_str("<w:b w:val=\"0\"/>");
                    }
                    if style.contains(Style::ITALIC) {
                        rpr.push_str("<w:i/>");
                    } else if look.is_some() {
                        rpr.push_str("<w:i w:val=\"0\"/>");
                    }
                    if style.contains(Style::SMALLCAPS) {
                        rpr.push_str("<w:smallCaps/>");
                    }
                    if style.contains(Style::STRIKE) {
                        rpr.push_str("<w:strike/>");
                    }
                    if let Some(c) = look.and_then(|l| l.color) {
                        let _ = write!(rpr, "<w:color w:val=\"{}\"/>", hex(c));
                    }
                    if let Some(sp) = look.and_then(|l| l.spacing_pt).filter(|s| s.is_finite()) {
                        let _ = write!(
                            rpr,
                            "<w:spacing w:val=\"{}\"/>",
                            twips(sp.clamp(-100.0, 100.0))
                        );
                    }
                    if let Some(size) = look.and_then(|l| l.size_pt) {
                        let half = (f64::from(size) * 2.0).round();
                        if half.is_finite() {
                            let half = half.clamp(2.0, 3276.0) as i64;
                            let _ =
                                write!(rpr, "<w:sz w:val=\"{half}\"/><w:szCs w:val=\"{half}\"/>");
                        }
                    }
                    if style.contains(Style::UNDERLINE) {
                        rpr.push_str("<w:u w:val=\"single\"/>");
                    } else if look.is_some() && in_link {
                        rpr.push_str("<w:u w:val=\"none\"/>");
                    }
                    if let Some(c) = look.and_then(|l| l.shade) {
                        let _ = write!(
                            rpr,
                            "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{}\"/>",
                            hex(c)
                        );
                    }
                    if style.contains(Style::SUP) {
                        rpr.push_str("<w:vertAlign w:val=\"superscript\"/>");
                    } else if style.contains(Style::SUB) {
                        rpr.push_str("<w:vertAlign w:val=\"subscript\"/>");
                    }
                    out.push_str("<w:r>");
                    if !rpr.is_empty() {
                        let _ = write!(out, "<w:rPr>{rpr}</w:rPr>");
                    }
                    self.text_parts(text, out);
                    out.push_str("</w:r>");
                }
                Inline::Link { href, content } => {
                    let target = if in_link { None } else { clean_href(href) };
                    match target {
                        Some(t) if t.starts_with('#') => {
                            let _ = write!(
                                out,
                                "<w:hyperlink w:anchor=\"{}\" w:history=\"1\">",
                                escape_attr(&bookmark_name(&t[1..]))
                            );
                            self.inlines(content, extra, true, out);
                            out.push_str("</w:hyperlink>");
                        }
                        Some(t) => {
                            let key = (self.part, t.clone());
                            let id = match self.link_rels.get(&key) {
                                Some(id) => id.clone(),
                                None => {
                                    let id = self.add_rel("hyperlink", t, true);
                                    self.link_rels.insert(key, id.clone());
                                    id
                                }
                            };
                            let _ = write!(out, "<w:hyperlink r:id=\"{id}\" w:history=\"1\">");
                            self.inlines(content, extra, true, out);
                            out.push_str("</w:hyperlink>");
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
                Inline::Break => out.push_str("<w:r><w:br/></w:r>"),
                Inline::Note(blocks) => self.note(blocks, out),
                Inline::Span { look, content } => {
                    if let Some(font) = &look.font {
                        if self.fonts.len() < MAX_FONTS
                            && !self.fonts.iter().any(|(f, _)| f == font)
                        {
                            self.fonts.push((font.clone(), look.family));
                        }
                    }
                    let saved = self.run_look.replace((**look).clone());
                    self.inlines(content, extra, in_link, out);
                    self.run_look = saved;
                }
                Inline::Float(f) => {
                    if self.in_note || self.in_float {
                        let shown = f.as_inlines();
                        self.inlines(&shown, extra, in_link, out);
                    } else {
                        self.float(f, out);
                    }
                }
                Inline::Anchor(name) => {
                    let n = self.next_bookmark;
                    self.next_bookmark += 1;
                    let _ = write!(
                        out,
                        "<w:bookmarkStart w:id=\"{n}\" w:name=\"{}\"/><w:bookmarkEnd w:id=\"{n}\"/>",
                        escape_attr(&bookmark_name(name))
                    );
                }
            }
        }
    }

    /// A float, anchored to the paragraph it is in and set where it says on
    /// the page.
    fn float(&mut self, f: &Float, out: &mut String) {
        let (cx, cy) = (emu(f.width_pt), emu(f.height_pt));
        let rot = ((f64::from(f.turn_deg).rem_euclid(360.0) * 60000.0).round() as i64)
            .clamp(0, 21_599_999);
        let xfrm = format!(
            "<a:xfrm rot=\"{rot}\"><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm>"
        );
        let (shape, body) = match &f.content {
            FloatContent::Picture { media, alt } => {
                let Some(file) = self.image_file(*media) else {
                    return;
                };
                let name = self.images[file].0.clone();
                let rid = match self.image_rels.get(&(self.part, file)) {
                    Some(r) => r.clone(),
                    None => {
                        let r = self.add_rel("image", format!("media/{name}"), false);
                        self.image_rels.insert((self.part, file), r.clone());
                        r
                    }
                };
                let alt = escape_attr(alt);
                (
                    false,
                    format!(
                        "<pic:pic><pic:nvPicPr><pic:cNvPr id=\"0\" name=\"{name}\" descr=\"{alt}\"/><pic:cNvPicPr/></pic:nvPicPr>\
                         <pic:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>\
                         <pic:spPr>{xfrm}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>"
                    ),
                )
            }
            FloatContent::Text(blocks) => {
                let mut text = String::new();
                let ctx = Ctx {
                    quote: false,
                    note: false,
                    align: Align::Left,
                    level: 0,
                };
                let saved = (self.in_float, self.run_look.take());
                self.in_float = true;
                self.blocks(blocks, &ctx, &mut text);
                self.in_float = saved.0;
                self.run_look = saved.1;
                if text.is_empty() {
                    text.push_str("<w:p/>");
                }
                // A turned box is one line, as a stamp is; an upright one
                // grows to hold its text.
                let (wrap, fit) = if f.turn_deg.abs() > 0.01 {
                    ("none", "<a:noAutofit/>")
                } else {
                    ("square", "<a:spAutoFit/>")
                };
                (
                    true,
                    format!(
                        "<wps:wsp><wps:cNvSpPr txBox=\"1\"/><wps:spPr>{xfrm}\
                         <a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln></wps:spPr>\
                         <wps:txbx><w:txbxContent>{text}</w:txbxContent></wps:txbx>\
                         <wps:bodyPr rot=\"0\" vert=\"horz\" wrap=\"{wrap}\" lIns=\"0\" tIns=\"0\" rIns=\"0\" bIns=\"0\" anchor=\"t\" anchorCtr=\"0\" upright=\"0\">{fit}</wps:bodyPr></wps:wsp>"
                    ),
                )
            }
            FloatContent::Line { color, width_pt } => (
                true,
                format!(
                    "<wps:wsp><wps:cNvCnPr/><wps:spPr>{xfrm}<a:prstGeom prst=\"line\"><a:avLst/></a:prstGeom>\
                     <a:ln w=\"{}\"><a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill></a:ln></wps:spPr><wps:bodyPr/></wps:wsp>",
                    emu(*width_pt),
                    hex(*color)
                ),
            ),
        };
        // After the box's text, which may hold pictures of its own.
        let n = self.next_picture;
        self.next_picture += 1;
        let (x, y) = (pos_emu(f.x_pt), pos_emu(f.y_pt));
        let behind = u8::from(f.behind);
        let uri = if shape {
            "http://schemas.microsoft.com/office/word/2010/wordprocessingShape"
        } else {
            "http://schemas.openxmlformats.org/drawingml/2006/picture"
        };
        let drawing = format!(
            "<w:drawing><wp:anchor distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\" simplePos=\"0\" \
             relativeHeight=\"{}\" behindDoc=\"{behind}\" locked=\"0\" layoutInCell=\"1\" allowOverlap=\"1\">\
             <wp:simplePos x=\"0\" y=\"0\"/>\
             <wp:positionH relativeFrom=\"page\"><wp:posOffset>{x}</wp:posOffset></wp:positionH>\
             <wp:positionV relativeFrom=\"page\"><wp:posOffset>{y}</wp:posOffset></wp:positionV>\
             <wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:effectExtent l=\"0\" t=\"0\" r=\"0\" b=\"0\"/><wp:wrapNone/>\
             <wp:docPr id=\"{n}\" name=\"Shape {n}\"/><wp:cNvGraphicFramePr/>\
             <a:graphic><a:graphicData uri=\"{uri}\">{body}</a:graphicData></a:graphic></wp:anchor></w:drawing>",
            n.saturating_add(1024)
        );
        if shape {
            let _ = write!(
                out,
                "<w:r><mc:AlternateContent><mc:Choice Requires=\"wps\">{drawing}</mc:Choice></mc:AlternateContent></w:r>"
            );
        } else {
            let _ = write!(out, "<w:r>{drawing}</w:r>");
        }
    }

    fn note(&mut self, blocks: &[Block], out: &mut String) {
        if self.in_note {
            // A note inside a note has nowhere to go; its text stays inline.
            let text = plain_blocks(blocks);
            let _ = write!(
                out,
                "<w:r><w:t xml:space=\"preserve\">[{}]</w:t></w:r>",
                escape(&text)
            );
            return;
        }
        let (part, in_note) = (self.part, self.in_note);
        self.part = 1;
        self.in_note = true;
        let mut body = String::new();
        let ctx = Ctx {
            note: true,
            ..Ctx::default()
        };
        self.blocks(blocks, &ctx, &mut body);
        self.part = part;
        self.in_note = in_note;
        let marker =
            "<w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteRef/></w:r>\
                      <w:r><w:t xml:space=\"preserve\"> </w:t></w:r>";
        // A note must end in a paragraph, and a table is not one.
        if body.ends_with("</w:tbl>") {
            body.push_str("<w:p/>");
        }
        let note = if body.starts_with("<w:p>") {
            let mut at = "<w:p>".len();
            if body[at..].starts_with("<w:pPr>") {
                if let Some(end) = body[at..].find("</w:pPr>") {
                    at += end + "</w:pPr>".len();
                }
            }
            body.insert_str(at, marker);
            body
        } else {
            format!("<w:p><w:pPr><w:pStyle w:val=\"FootnoteText\"/></w:pPr>{marker}</w:p>{body}")
        };
        self.notes.push(note);
        let id = self.notes.len();
        let _ = write!(
            out,
            "<w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteReference w:id=\"{id}\"/></w:r>"
        );
    }

    /// The file that a picture is written to, or `None` when Word cannot show
    /// it (a vector picture).
    fn image_file(&mut self, id: MediaId) -> Option<usize> {
        if let Some(found) = self.image_files.get(&id) {
            return *found;
        }
        let found = self.media.get(id).and_then(|item| {
            let (ext, bytes) = match item.mime.as_str() {
                "image/png" => ("png", item.bytes.clone()),
                "image/jpeg" => ("jpg", item.bytes.clone()),
                "image/gif" => ("gif", item.bytes.clone()),
                mime if mime.starts_with("image/svg") => return None,
                _ => {
                    let img = image::load_from_memory(&item.bytes).ok()?;
                    let mut png = Cursor::new(Vec::new());
                    img.write_to(&mut png, image::ImageFormat::Png).ok()?;
                    ("png", png.into_inner())
                }
            };
            self.ext_used[match ext {
                "png" => 0,
                "jpg" => 1,
                _ => 2,
            }] = true;
            let name = format!("image{}.{ext}", self.images.len() + 1);
            self.images.push((name, bytes));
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
        let fallback = |out: &mut String| {
            if !alt.is_empty() {
                let _ = write!(
                    out,
                    "<w:r><w:t xml:space=\"preserve\">{}</w:t></w:r>",
                    escape(alt)
                );
            }
        };
        let Some(file) = self.image_file(id) else {
            return fallback(out);
        };
        let (name, bytes) = (self.images[file].0.clone(), &self.images[file].1);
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
        let rid = match self.image_rels.get(&(self.part, file)) {
            Some(r) => r.clone(),
            None => {
                let r = self.add_rel("image", format!("media/{name}"), false);
                self.image_rels.insert((self.part, file), r.clone());
                r
            }
        };
        let n = self.next_picture;
        self.next_picture += 1;
        let (cx, cy) = (emu(w), emu(h));
        let alt = escape_attr(alt);
        let _ = write!(
            out,
            "<w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\">\
             <wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:docPr id=\"{n}\" name=\"Picture {n}\" descr=\"{alt}\"/>\
             <wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect=\"1\"/></wp:cNvGraphicFramePr>\
             <a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\">\
             <pic:pic><pic:nvPicPr><pic:cNvPr id=\"0\" name=\"{name}\" descr=\"{alt}\"/><pic:cNvPicPr/></pic:nvPicPr>\
             <pic:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>\
             <pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm>\
             <a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>\
             </wp:inline></w:drawing></w:r>"
        );
    }
}

/// A cell's borders and shading. A side without a border is written as none,
/// so the look is the source's and not a table style's.
fn cell_look_xml(cell: &CellLook) -> String {
    let mut out = String::from("<w:tcBorders>");
    for (side, b) in [
        ("top", cell.top),
        ("left", cell.left),
        ("bottom", cell.bottom),
        ("right", cell.right),
    ] {
        match b {
            Some(b) => out.push_str(&border_xml(side, &b, 0)),
            None => {
                let _ = write!(out, "<w:{side} w:val=\"nil\"/>");
            }
        }
    }
    out.push_str("</w:tcBorders>");
    if let Some(c) = cell.shade {
        let _ = write!(
            out,
            "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{}\"/>",
            hex(c)
        );
    }
    out
}

// ---------------------------------------------------------------------------
// Table layout on the grid.

pub(super) enum Placed {
    /// The cell at this index of the model's row.
    Cell(usize),
    /// A cell that a merged cell above covers, with the span of the merge.
    Cont(usize),
    /// An empty cell that fills the row out to the grid.
    Pad,
}

pub(super) struct RowPlan {
    pub(super) cells: Vec<Placed>,
    pub(super) width: usize,
}

/// Puts continuation cells at `col` for every merge from above that starts
/// there, and carries the merges that go on to the next row.
fn take_covered(
    col: &mut usize,
    cells: &mut Vec<Placed>,
    covers: &HashMap<usize, (u32, usize)>,
    next: &mut HashMap<usize, (u32, usize)>,
) {
    while let Some(&(left, span)) = covers.get(col) {
        cells.push(Placed::Cont(span));
        if left > 1 {
            next.insert(*col, (left - 1, span));
        }
        *col += span;
    }
}

/// Places the model's cells on a grid, with continuation cells under every
/// cell that spans rows, and pads short rows with empty cells.
pub(super) fn layout(rows: &[Vec<Cell>]) -> Vec<RowPlan> {
    // For each grid column where a merge started above: the rows it still
    // covers and its span.
    let mut covers: HashMap<usize, (u32, usize)> = HashMap::new();
    let mut plans: Vec<RowPlan> = Vec::new();
    for row in rows {
        let mut cells: Vec<Placed> = Vec::new();
        let mut col = 0usize;
        let mut next: HashMap<usize, (u32, usize)> = HashMap::new();
        for (i, cell) in row.iter().enumerate() {
            take_covered(&mut col, &mut cells, &covers, &mut next);
            let span = cell.col_span.clamp(1, MAX_GRID_SPAN) as usize;
            cells.push(Placed::Cell(i));
            if cell.row_span > 1 {
                next.insert(col, (cell.row_span - 1, span));
            }
            col += span;
        }
        take_covered(&mut col, &mut cells, &covers, &mut next);
        covers = next;
        plans.push(RowPlan { cells, width: col });
    }
    let ncols = plans.iter().map(|p| p.width).max().unwrap_or(0).max(1);
    for plan in &mut plans {
        while plan.width < ncols {
            plan.cells.push(Placed::Pad);
            plan.width += 1;
        }
    }
    plans
}
