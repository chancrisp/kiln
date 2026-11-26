//! Helpers shared by the document tests.

#![allow(dead_code)]

use std::io::Cursor;

use kiln_doc::model::{
    Align, Block, Cell, Document, Inline, NumStyle, Ordered, PageSetup, Style, Table,
};

pub fn text(s: &str) -> Inline {
    Inline::Text {
        text: s.to_string(),
        style: Style::empty(),
    }
}

pub fn styled(s: &str, style: Style) -> Inline {
    Inline::Text {
        text: s.to_string(),
        style,
    }
}

pub fn para(s: &str) -> Block {
    Block::Paragraph {
        content: vec![text(s)],
        align: Align::Left,
    }
}

/// A small valid PNG.
pub fn tiny_png() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 30, 30, 255]));
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// A model with every kind of block and inline in it, with one picture.
pub fn everything() -> Document {
    let mut doc = Document::default();
    let png = doc.media.add("image/png", tiny_png(), "image1.png");
    doc.meta.title = Some("Everything".to_string());
    doc.meta.authors = vec!["Ada Lovelace".to_string(), "Grace Hopper".to_string()];
    doc.meta.language = Some("en-GB".to_string());
    doc.meta.date = Some("2026-11-14".to_string());
    doc.page = Some(PageSetup {
        width_pt: 595.0,
        height_pt: 842.0,
        margins_pt: [72.0; 4],
    });

    let mut styles = vec![text("Plain, ")];
    for (name, style) in [
        ("bold", Style::BOLD),
        ("italic", Style::ITALIC),
        ("underline", Style::UNDERLINE),
        ("strike", Style::STRIKE),
        ("sup", Style::SUP),
        ("sub", Style::SUB),
        ("code", Style::CODE),
        ("both", Style::BOLD | Style::ITALIC),
    ] {
        styles.push(styled(name, style));
        styles.push(text(" and "));
    }
    styles.push(text("done."));

    doc.blocks = vec![
        Block::Heading {
            level: 1,
            content: vec![text("Everything")],
            id: Some("top".to_string()),
        },
        Block::Heading {
            level: 3,
            content: vec![
                text("A "),
                styled("styled", Style::ITALIC),
                text(" heading"),
            ],
            id: None,
        },
        Block::Paragraph {
            content: styles,
            align: Align::Center,
        },
        Block::Paragraph {
            content: vec![styled("Small caps", Style::SMALLCAPS), text(" text.")],
            align: Align::Right,
        },
        Block::Paragraph {
            content: vec![
                text("See "),
                Inline::Link {
                    href: "https://a.example/page".to_string(),
                    content: vec![text("the "), styled("link", Style::BOLD)],
                },
                text(" now"),
                Inline::Break,
                text("after the break "),
                Inline::Image {
                    media: png,
                    alt: "red square".to_string(),
                    width_pt: Some(150.0),
                    height_pt: Some(75.0),
                },
                text(" then "),
                Inline::Anchor("here".to_string()),
                text("an anchor and a note"),
                Inline::Note(vec![para("The note text.")]),
                text("."),
            ],
            align: Align::Left,
        },
        Block::List {
            ordered: Some(Ordered {
                start: 3,
                style: NumStyle::Decimal,
            }),
            items: vec![
                vec![para("three")],
                vec![
                    para("four"),
                    Block::List {
                        ordered: None,
                        items: vec![vec![para("nested one")], vec![para("nested two")]],
                    },
                ],
            ],
        },
        Block::List {
            ordered: None,
            items: vec![vec![para("clay")], vec![para("glaze")]],
        },
        Block::Table(Table {
            look: None,
            caption: vec![text("A caption")],
            head_rows: 1,
            rows: vec![
                vec![
                    Cell {
                        blocks: vec![para("Name")],
                        ..Default::default()
                    },
                    Cell {
                        blocks: vec![para("Qty")],
                        align: Align::Right,
                        ..Default::default()
                    },
                ],
                vec![Cell {
                    blocks: vec![para("spanning both columns")],
                    col_span: 2,
                    ..Default::default()
                }],
                vec![
                    Cell {
                        blocks: vec![para("pot")],
                        row_span: 1,
                        ..Default::default()
                    },
                    Cell {
                        blocks: vec![para("4"), para("second paragraph")],
                        align: Align::Right,
                        ..Default::default()
                    },
                ],
            ],
            widths: Vec::new(),
        }),
        Block::Quote(vec![para("quoted"), para("more")]),
        Block::Code {
            text: "fn main() {\n\n    let x = 1 < 2;\n}".to_string(),
            lang: Some("rust".to_string()),
        },
        Block::Rule,
        Block::PageBreak,
        para("the end"),
    ];
    doc
}

/// The same facts as `everything()`, less what Markdown cannot carry: heading
/// ids, alignment, small capitals, page breaks and picture sizes outside a
/// table written as HTML.
pub fn degrade_for_md(blocks: &mut Vec<Block>) {
    blocks.retain(|b| !matches!(b, Block::PageBreak));
    for block in blocks.iter_mut() {
        match block {
            Block::Heading { id, content, .. } => {
                *id = None;
                degrade_inlines(content);
            }
            Block::Paragraph { align, content } => {
                *align = Align::Left;
                degrade_inlines(content);
            }
            Block::List { items, .. } => items.iter_mut().for_each(degrade_for_md),
            Block::Quote(inner) => degrade_for_md(inner),
            _ => {}
        }
    }
}

fn degrade_inlines(inlines: &mut [Inline]) {
    for inline in inlines.iter_mut() {
        match inline {
            Inline::Text { style, .. } => style.remove(Style::SMALLCAPS),
            Inline::Link { content, .. } => degrade_inlines(content),
            Inline::Note(blocks) => degrade_for_md(blocks),
            _ => {}
        }
    }
}
