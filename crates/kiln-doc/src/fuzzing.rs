//! The bodies of the fuzz targets in `fuzz/fuzz_targets`, and of the tests
//! that run them over the fixtures. A body returns normally for any input that
//! the engine reads, writes or refuses with an [`crate::Error`]; a panic, a
//! hang or an abort is a finding. Not a stable API.

use crate::model::{
    Align, Block, Cell, Document, Float, FloatContent, Inline, NumStyle, Ordered, Style, Table,
};
use crate::{pdf, read, sheet, write};

/// Reads `data` as a document of the type `ext`, then writes what was read
/// back out in the same type.
fn document(data: &[u8], ext: &str) {
    if let Ok(doc) = read::read(data, ext, None, &|| false) {
        let _ = write::write(&doc, ext);
    }
}

/// Reads `data` as a workbook of the type `ext`, then writes it back out as
/// that type's own format where Kiln writes one.
fn workbook(data: &[u8], ext: &str) {
    if let Ok(book) = sheet::read(data, ext, &|| false) {
        let _ = sheet::write(&book, ext);
        let _ = sheet::table::to_document(&book);
    }
}

/// The DOCX reader and writer.
pub fn docx(data: &[u8]) {
    document(data, "docx");
}

/// The ODT reader and writer.
pub fn odt(data: &[u8]) {
    document(data, "odt");
}

/// The RTF reader and writer.
pub fn rtf(data: &[u8]) {
    document(data, "rtf");
}

/// The HTML reader and writer.
pub fn html(data: &[u8]) {
    document(data, "html");
}

/// The Markdown reader and writer.
pub fn md(data: &[u8]) {
    document(data, "md");
}

/// The EPUB reader and writer.
pub fn epub(data: &[u8]) {
    document(data, "epub");
}

/// The PDF structure reader, on a PDF that the forms check lets through.
pub fn pdf_read(data: &[u8]) {
    if let Ok(pdf) = lopdf::Document::load_mem(data) {
        if !pdf.is_encrypted() && read::pdf::forms_are_safe(&pdf) {
            let _ = read::pdf::read_pdf(&pdf, &|| false);
        }
    }
}

/// The MOBI reader.
pub fn mobi(data: &[u8]) {
    let _ = read::read(data, "mobi", None, &|| false);
}

/// The XLSX reader and writer.
pub fn xlsx(data: &[u8]) {
    workbook(data, "xlsx");
}

/// The ODS reader and writer.
pub fn ods(data: &[u8]) {
    workbook(data, "ods");
}

/// The CSV reader and writer.
pub fn csv(data: &[u8]) {
    workbook(data, "csv");
}

/// Builds a document from `data` and writes it as a PDF. The result is a PDF
/// or a [`crate::Error`].
pub fn typst_markup(data: &[u8]) {
    let doc = document_from(data);
    let _ = pdf::to_pdf(&doc, &|| false);
}

/// Reads bytes as choices.
struct Bytes<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bytes<'_> {
    fn left(&self) -> bool {
        self.at < self.data.len()
    }

    fn next(&mut self) -> u8 {
        let b = self.data.get(self.at).copied().unwrap_or(0);
        self.at += 1;
        b
    }

    /// A string of up to 24 bytes, any of which may be broken UTF-8.
    fn string(&mut self) -> String {
        let len = usize::from(self.next() % 24);
        let end = (self.at + len).min(self.data.len());
        let s = String::from_utf8_lossy(&self.data[self.at.min(end)..end]).into_owned();
        self.at = end;
        s
    }
}

/// A document made from `data`: every block and inline kind can come up, with
/// nesting, spans that run past the table and pictures that are not pictures.
pub fn document_from(data: &[u8]) -> Document {
    let mut doc = Document::default();
    let png = doc.media.add("image/png", tiny_png(), "a.png");
    let junk = doc.media.add(
        "image/png",
        data.iter().take(64).copied().collect(),
        "b.png",
    );
    let mut bytes = Bytes { data, at: 0 };
    while bytes.left() && doc.blocks.len() < 40 {
        let block = block(&mut bytes, &[png, junk], 0);
        doc.blocks.push(block);
    }
    doc
}

fn block(b: &mut Bytes, media: &[crate::MediaId], depth: u8) -> Block {
    let kind = b.next() % if depth > 3 { 4 } else { 10 };
    match kind {
        0 => Block::Heading {
            level: b.next() % 8,
            content: inlines(b, media, 0),
            id: Some(b.string()),
        },
        1 | 2 => Block::Paragraph {
            content: inlines(b, media, 0),
            align: [Align::Left, Align::Center, Align::Right, Align::Justify]
                [usize::from(b.next() % 4)],
        },
        3 => Block::Code {
            text: b.string(),
            lang: Some(b.string()),
        },
        4 => Block::List {
            ordered: (b.next() % 2 == 0).then(|| Ordered {
                start: u32::from(b.next()),
                style: [
                    NumStyle::Decimal,
                    NumStyle::LowerAlpha,
                    NumStyle::UpperAlpha,
                    NumStyle::LowerRoman,
                    NumStyle::UpperRoman,
                ][usize::from(b.next() % 5)],
            }),
            items: (0..b.next() % 4)
                .map(|_| blocks(b, media, depth + 1))
                .collect(),
        },
        5 => {
            let cols = usize::from(b.next() % 5);
            let rows = usize::from(b.next() % 5);
            Block::Table(Table {
                look: None,
                caption: inlines(b, media, 0),
                head_rows: usize::from(b.next() % 4),
                rows: (0..rows)
                    .map(|_| {
                        (0..cols)
                            .map(|_| Cell {
                                blocks: blocks(b, media, depth + 1),
                                col_span: u32::from(b.next() % 4),
                                row_span: u32::from(b.next() % 4),
                                align: Align::Right,
                            })
                            .collect()
                    })
                    .collect(),
                widths: (0..b.next() % 4)
                    .map(|_| f32::from(b.next()) / 100.0)
                    .collect(),
            })
        }
        6 => Block::Quote(blocks(b, media, depth + 1)),
        7 => Block::Rule,
        8 => Block::PageBreak,
        _ => Block::Paragraph {
            content: inlines(b, media, 0),
            align: Align::Left,
        },
    }
}

fn blocks(b: &mut Bytes, media: &[crate::MediaId], depth: u8) -> Vec<Block> {
    (0..b.next() % 3).map(|_| block(b, media, depth)).collect()
}

fn inlines(b: &mut Bytes, media: &[crate::MediaId], depth: u8) -> Vec<Inline> {
    (0..b.next() % 6)
        .map(|_| match b.next() % if depth > 2 { 3 } else { 8 } {
            0 | 1 => Inline::Text {
                text: b.string(),
                style: {
                    let mut s = Style::empty();
                    for one in [
                        Style::BOLD,
                        Style::ITALIC,
                        Style::UNDERLINE,
                        Style::STRIKE,
                        Style::SUP,
                        Style::SUB,
                        Style::CODE,
                        Style::SMALLCAPS,
                    ] {
                        if b.next() % 4 == 0 {
                            s.insert(one);
                        }
                    }
                    s
                },
            },
            2 => Inline::Break,
            3 => Inline::Link {
                href: b.string(),
                content: inlines(b, media, depth + 1),
            },
            4 => Inline::Image {
                media: media[usize::from(b.next()) % media.len()],
                alt: b.string(),
                width_pt: (b.next() % 2 == 0).then(|| f32::from(b.next()) * 10.0),
                height_pt: (b.next() % 2 == 0).then(|| f32::from(b.next()) * 10.0),
            },
            5 => Inline::Note(blocks(b, media, 4)),
            6 => Inline::Float(Box::new(Float {
                x_pt: f32::from(b.next()) * 3.0 - 100.0,
                y_pt: f32::from(b.next()) * 3.0 - 100.0,
                width_pt: f32::from(b.next()) * 2.0,
                height_pt: f32::from(b.next()) * 2.0,
                turn_deg: f32::from(b.next()) * 1.5,
                behind: b.next() % 2 == 0,
                repeats: b.next() % 4 == 0,
                content: match b.next() % 3 {
                    0 => FloatContent::Picture {
                        media: media[usize::from(b.next()) % media.len()],
                        alt: b.string(),
                    },
                    1 => FloatContent::Text(blocks(b, media, 4)),
                    _ => FloatContent::Line {
                        color: [b.next(), b.next(), b.next()],
                        width_pt: f32::from(b.next()) / 10.0,
                    },
                },
            })),
            _ => Inline::Anchor(b.string()),
        })
        .collect()
}

/// A 2 by 2 PNG.
fn tiny_png() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 30, 30, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .expect("a PNG writes to memory");
    out.into_inner()
}
