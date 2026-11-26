//! The PDF structure reader keeps how a page looks: the title, fonts, sizes
//! and colours, tables drawn with lines, links, columns, pictures and bullets
//! drawn as shapes, on PDFs made here with known layouts.

use std::io::Read as _;

use kiln_doc::model::{Align, Block, BlockLook, Inline, RunLook};
use kiln_doc::read::pdf::read_pdf;
use lopdf::{dictionary, Document, Object, Stream};

/// A PDF of one Letter page drawing `content`, with Helvetica as `F1`,
/// Helvetica-Bold as `F2`, Courier as `F3`, a 2 by 2 picture as `Im1` and, when given, a link
/// to `uri` over `rect` (left, bottom, right, top).
fn make(content: &str, link: Option<(&str, [f32; 4])>) -> Vec<u8> {
    make_pages(&[content], link)
}

fn make_pages(contents: &[&str], link: Option<(&str, [f32; 4])>) -> Vec<u8> {
    make_sized(contents, link, 612.0, 792.0)
}

fn make_sized(contents: &[&str], link: Option<(&str, [f32; 4])>, w: f32, h: f32) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let f1 = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding"
    });
    let f2 = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica-Bold",
        "Encoding" => "WinAnsiEncoding"
    });
    let f3 = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier",
        "Encoding" => "WinAnsiEncoding"
    });
    let image = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 2, "Height" => 2,
            "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8
        },
        vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255],
    ));
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => f1, "F2" => f2, "F3" => f3 },
        "XObject" => dictionary! { "Im1" => image },
    });
    let mut kids: Vec<Object> = Vec::new();
    for content in contents {
        let id = doc.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
        let mut page = dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => id,
            "MediaBox" => vec![0.into(), 0.into(), Object::Real(w), Object::Real(h)],
            "Resources" => resources,
        };
        if let Some((uri, r)) = link {
            let annot = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Link",
                "Rect" => r.iter().map(|v| Object::Real(*v)).collect::<Vec<_>>(),
                "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal(uri) },
            });
            page.set("Annots", vec![annot.into()]);
        }
        kids.push(doc.add_object(page).into());
    }
    let count = kids.len() as i64;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn read(bytes: &[u8]) -> kiln_doc::Document {
    let pdf = Document::load_mem(bytes).unwrap();
    read_pdf(&pdf, &|| false).unwrap()
}

/// Text drawn at `x`, `y` (from the top of the page) in font `f` at `size`.
fn text(f: u8, size: f32, x: f32, y: f32, words: &str) -> String {
    format!("BT /F{f} {size} Tf {x} {} Td ({words}) Tj ET\n", 792.0 - y)
}

/// Lines of body text, 11 pt on 14 pt, from `y` at `x`.
fn body(x: f32, y: f32, lines: &[&str]) -> String {
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| text(1, 11.0, x, y + 14.0 * i as f32, l))
        .collect()
}

const LINE: &str = "Stoneware is fired hot and slow so the clay body turns to stone";
/// A line of body text that reaches across most of the page.
const WIDE: &str =
    "Stoneware is fired hot and slow so that the clay body turns to stone and keeps its shape well";

/// The text of inlines, through spans and links.
fn plain(inlines: &[Inline]) -> String {
    inlines
        .iter()
        .map(|i| match i {
            Inline::Text { text, .. } => text.clone(),
            Inline::Span { content, .. } | Inline::Link { content, .. } => plain(content),
            _ => String::new(),
        })
        .collect()
}

/// Every run look in inlines, through links.
fn run_looks(inlines: &[Inline]) -> Vec<&RunLook> {
    let mut out = Vec::new();
    for i in inlines {
        match i {
            Inline::Span { look, content } => {
                out.push(&**look);
                out.extend(run_looks(content));
            }
            Inline::Link { content, .. } => out.extend(run_looks(content)),
            _ => {}
        }
    }
    out
}

fn content_of(b: &Block) -> &[Inline] {
    match b.plain() {
        Block::Heading { content, .. } | Block::Paragraph { content, .. } => content,
        _ => &[],
    }
}

fn all_text(blocks: &[Block]) -> String {
    let mut out = String::new();
    for b in blocks {
        match b.plain() {
            Block::List { items, .. } => items.iter().for_each(|i| out.push_str(&all_text(i))),
            Block::Table(t) => t
                .rows
                .iter()
                .flatten()
                .for_each(|c| out.push_str(&all_text(&c.blocks))),
            _ => out.push_str(&plain(content_of(b))),
        }
        out.push('|');
    }
    out
}

#[test]
fn a_big_centred_first_heading_is_the_title_with_its_font_and_size() {
    // Helvetica-Bold at 24 pt: "Kiln Report" is about 136 pt wide.
    let content = text(2, 24.0, 238.0, 90.0, "Kiln Report")
        + &body(72.0, 130.0, &[WIDE, WIDE, "and keeps its shape."])
        + &text(2, 15.0, 72.0, 200.0, "Firing")
        + &body(72.0, 225.0, &[WIDE, WIDE, "when it is done."]);
    let doc = read(&make(&content, None));
    let first = &doc.blocks[0];
    let look: &BlockLook = first.look().expect("the title has a look");
    assert!(look.title, "{look:?}");
    assert_eq!(look.align, Some(Align::Center));
    assert!(matches!(first.plain(), Block::Heading { level: 1, .. }));
    let runs = run_looks(content_of(first));
    assert_eq!(runs[0].size_pt, Some(24.0));
    assert_eq!(
        runs[0].font.as_deref(),
        Some("Arial"),
        "Helvetica is drawn as Arial"
    );
    // The heading below is the first level of headings under the title.
    let firing = doc
        .blocks
        .iter()
        .find(|b| plain(content_of(b)) == "Firing")
        .expect("the heading");
    assert!(matches!(firing.plain(), Block::Heading { level: 1, .. }));
    assert!(!firing.look().is_some_and(|l| l.title));
}

#[test]
fn the_colour_and_size_of_text_are_kept() {
    let content = format!(
        "0.8 0.1 0.1 rg {}0 g {}",
        text(1, 13.0, 72.0, 100.0, "Red words at thirteen points"),
        body(72.0, 130.0, &[LINE, LINE, "and the rest."])
    );
    let doc = read(&make(&content, None));
    let runs = run_looks(content_of(&doc.blocks[0]));
    assert_eq!(runs[0].color, Some([204, 26, 26]));
    assert_eq!(runs[0].size_pt, Some(13.0));
    let rest = run_looks(content_of(&doc.blocks[1]));
    assert_eq!(rest[0].color, Some([0, 0, 0]));
}

#[test]
fn a_grid_of_lines_is_a_table_with_its_lines_as_cell_borders() {
    // Three rows of two cells, 150 pt and 200 pt wide, 20 pt high.
    let mut content = String::from("0.5 w 0 G\n");
    for k in 0..4 {
        let y = 792.0 - (200.0 + 20.0 * k as f32);
        content += &format!("72 {y} m 422 {y} l S\n");
    }
    for x in [72.0, 222.0, 422.0] {
        content += &format!("{x} {} m {x} {} l S\n", 792.0 - 200.0, 792.0 - 260.0);
    }
    for (r, (a, b)) in [("Cone", "Temperature"), ("06", "999 C"), ("6", "1222 C")]
        .into_iter()
        .enumerate()
    {
        content += &text(1, 10.0, 78.0, 214.0 + 20.0 * r as f32, a);
        content += &text(1, 10.0, 228.0, 214.0 + 20.0 * r as f32, b);
    }
    content += &body(72.0, 100.0, &[LINE, LINE, "and a table."]);
    let doc = read(&make(&content, None));
    let table = doc
        .blocks
        .iter()
        .find_map(|b| match b.plain() {
            Block::Table(t) => Some(t),
            _ => None,
        })
        .expect("a table");
    assert_eq!(table.rows.len(), 3);
    assert!(table.rows.iter().all(|r| r.len() == 2));
    let look = table.look.as_deref().expect("the table has a look");
    let first = &look.cells[0][0];
    assert!(first.top.is_some() && first.left.is_some() && first.bottom.is_some());
    let w = look.width_pt.unwrap_or(0.0);
    assert!((w - 350.0).abs() < 2.0, "{w}");
    assert!(all_text(&doc.blocks).contains("1222 C"));
}

#[test]
fn a_link_over_text_is_a_hyperlink() {
    let content = body(
        72.0,
        100.0,
        &["See the kiln at the site for more.", LINE, "The end."],
    );
    // "See the kiln" is the first 70 or so points of the first line.
    let link = ("https://example.org/kiln", [70.0, 688.0, 130.0, 702.0]);
    let doc = read(&make(&content, Some(link)));
    let found = content_of(&doc.blocks[0]).iter().find_map(|i| match i {
        Inline::Link { href, content } => Some((href.clone(), plain(content))),
        _ => None,
    });
    let (href, words) = found.expect("a link");
    assert_eq!(href, "https://example.org/kiln");
    assert!(words.contains("See"), "{words}");
}

#[test]
fn a_link_across_two_lines_is_only_its_own_words() {
    let content = body(
        72.0,
        100.0,
        &[
            "Plain words lead the way on to the",
            "studio site and then plain words again.",
            "The end.",
        ],
    );
    // The rectangle is over both lines whole; the quadrilaterals are "the"
    // at the end of the first line and "studio site" at the start of the
    // second.
    let link = ("https://example.org/notes", [70.0, 674.0, 260.0, 702.0]);
    let mut pdf = Document::load_mem(&make(&content, Some(link))).unwrap();
    let id = pdf
        .objects
        .iter()
        .find(|(_, o)| {
            o.as_dict().is_ok_and(|d| {
                d.get(b"Subtype")
                    .is_ok_and(|s| s.as_name().is_ok_and(|n| n == b"Link"))
            })
        })
        .map(|(id, _)| *id)
        .unwrap();
    let quads: Vec<Object> = [
        222.0, 688.0, 250.0, 688.0, 250.0, 702.0, 222.0, 702.0, //
        70.0, 674.0, 126.0, 674.0, 126.0, 688.0, 70.0, 688.0,
    ]
    .iter()
    .map(|v| Object::Real(*v))
    .collect();
    pdf.get_object_mut(id)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("QuadPoints", quads);
    let mut bytes = Vec::new();
    pdf.save_to(&mut bytes).unwrap();
    let doc = read(&bytes);
    fn links(inlines: &[Inline], out: &mut String) {
        for i in inlines {
            match i {
                Inline::Link { content, .. } => {
                    out.push_str(&plain(content));
                    out.push('|');
                }
                Inline::Span { content, .. } => links(content, out),
                _ => {}
            }
        }
    }
    let mut words = String::new();
    for b in &doc.blocks {
        links(content_of(b), &mut words);
    }
    assert!(words.contains("the") && words.contains("studio"), "{words}");
    assert!(
        !words.contains("Plain") && !words.contains("on to"),
        "{words}"
    );
    assert!(!words.contains("then"), "{words}");
    // A link with a look of its own is underlined in RTF only where the PDF
    // draws a line under it, as in DOCX: here it draws none.
    let rtf = String::from_utf8(kiln_doc::write::write(&doc, "rtf").unwrap()).unwrap();
    let before = rtf.find("studio").unwrap();
    let start = rtf[..before].rfind('{').unwrap();
    assert!(
        !rtf[start..before].contains("\\ul"),
        "{}",
        &rtf[start..before + 20]
    );
}

#[test]
fn two_columns_drawn_one_after_the_other_are_read_in_column_order() {
    let left = "The first column holds one half of these words";
    let right = "The second column holds the other half of them";
    let lines = |w: &'static str| -> Vec<&'static str> { vec![w; 12] };
    let mut content = body(72.0, 100.0, &lines(left));
    content += &body(320.0, 100.0, &lines(right));
    let doc = read(&make(&content, None));
    let text = all_text(&doc.blocks);
    let (a, b) = (text.find("first").unwrap(), text.find("second").unwrap());
    assert!(a < b, "{text}");
    assert!(
        text.rfind("first").unwrap() < b,
        "the first column comes whole first: {text}"
    );
    assert!(
        doc.blocks.iter().any(|b| b
            .look()
            .and_then(|l| l.columns)
            .is_some_and(|(n, _)| n == 2)),
        "a part of two columns starts"
    );
}

#[test]
fn a_picture_is_placed_at_its_size() {
    let content = body(72.0, 100.0, &[LINE, LINE, "and a picture."])
        + "q 120 0 0 60 72 560 cm /Im1 Do Q\n"
        + &body(72.0, 260.0, &[LINE, "and after it."]);
    let doc = read(&make(&content, None));
    let image = doc
        .blocks
        .iter()
        .flat_map(|b| content_of(b).iter())
        .find_map(|i| match i {
            Inline::Image {
                width_pt,
                height_pt,
                ..
            } => Some((*width_pt, *height_pt)),
            _ => None,
        })
        .expect("a picture");
    assert_eq!(image, (Some(120.0), Some(60.0)));
    assert_eq!(doc.media.items().len(), 1);
}

#[test]
fn a_small_square_drawn_before_lines_is_their_bullet() {
    let mut content = body(72.0, 100.0, &[LINE, LINE, "and a list:"]);
    for k in 0..3 {
        let y = 160.0 + 14.0 * k as f32;
        content += &format!("0 g 74 {} 4 4 re f\n", 792.0 - y + 1.0);
        content += &text(1, 11.0, 86.0, y, "an item of the list");
    }
    let doc = read(&make(&content, None));
    let list = doc.blocks.iter().find_map(|b| match b.plain() {
        Block::List { ordered, items } => Some((*ordered, items.len())),
        _ => None,
    });
    assert_eq!(list, Some((None, 3)), "{:?}", doc.blocks);
}

#[test]
fn a_document_without_looks_writes_the_same_docx_as_before() {
    // The looks are only written for a document that has them: no kerning,
    // no compatibility mode, no font table.
    let doc = kiln_doc::read::read(b"A paragraph.\n\nAnother.\n", "txt", None, &|| false).unwrap();
    let bytes = kiln_doc::write::write(&doc, "docx").unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut part = |name: &str| {
        let mut s = String::new();
        zip.by_name(name).unwrap().read_to_string(&mut s).unwrap();
        s
    };
    assert!(!part("word/settings.xml").contains("compatibilityMode"));
    assert!(!part("word/styles.xml").contains("w:kern"));
    assert!(zip.by_name("word/fontTable.xml").is_err());
}

#[test]
fn a_title_read_from_a_pdf_is_written_as_word_s_title_style_centred() {
    let content = text(2, 24.0, 238.0, 90.0, "Kiln Report")
        + &body(72.0, 130.0, &[WIDE, WIDE, "and more."])
        + &text(2, 15.0, 72.0, 200.0, "Firing")
        + &body(72.0, 225.0, &[WIDE, WIDE, "when it is done."]);
    let doc = read(&make(&content, None));
    let bytes = kiln_doc::write::write(&doc, "docx").unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    zip.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(xml.contains("<w:pStyle w:val=\"Title\"/>"), "{xml}");
    assert!(xml.contains("<w:jc w:val=\"center\"/>"));
    assert!(xml.contains("w:ascii=\"Arial\""));
    assert!(xml.contains("<w:sz w:val=\"48\"/>"));
    let mut settings = String::new();
    zip.by_name("word/settings.xml")
        .unwrap()
        .read_to_string(&mut settings)
        .unwrap();
    assert!(settings.contains("compatibilityMode"));
}

#[test]
fn pages_drawn_as_pictures_each_fill_their_page() {
    let png = {
        let img = image::RgbImage::from_pixel(8, 8, image::Rgb([200, 100, 50]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    };
    let doc = kiln_doc::read::pdf::pages_as_pictures(vec![
        ("image/png", png.clone(), 612.0, 792.0),
        ("image/png", png, 612.0, 792.0),
    ])
    .unwrap();
    assert_eq!(doc.blocks.len(), 2);
    let page = doc.page.expect("a page size");
    assert_eq!(
        (page.width_pt, page.height_pt, page.margins_pt),
        (612.0, 792.0, [0.0; 4])
    );
    assert!(doc.blocks[1].look().is_some_and(|l| l.page_break_before));
    assert!(matches!(
        content_of(&doc.blocks[0]).first(),
        Some(Inline::Image { width_pt: Some(w), height_pt: Some(h), .. }) if *w == 612.0 && *h == 792.0
    ));
}

#[test]
fn a_line_of_a_table_of_contents_is_its_title_a_dotted_tab_and_its_page() {
    let lines = [
        "Preface ........................................................ 7",
        "Getting Started .............................................. 12",
        "Choosing a Licence ......................................... 25",
    ];
    let content =
        body(72.0, 100.0, &[LINE, LINE, "and the contents:"]) + &body(72.0, 160.0, &lines);
    let doc = read(&make(&content, None));
    let toc: Vec<&Block> = doc
        .blocks
        .iter()
        .filter(|b| {
            b.look()
                .is_some_and(|l| l.tabs.iter().any(|t| t.leader == kiln_doc::TabLeader::Dots))
        })
        .collect();
    assert_eq!(toc.len(), 3, "{:?}", doc.blocks);
    let text = plain(content_of(toc[1]));
    assert_eq!(text, "Getting Started	12");
}

#[test]
fn a_page_of_absurd_size_is_read_in_good_time() {
    let content = body(72.0, 100.0, &[LINE, LINE, "and the end."]);
    let started = std::time::Instant::now();
    for (w, h) in [(1.0e9, 792.0), (20.0, 792.0), (612.0, 1.0e7)] {
        let bytes = make_sized(&[&content], None, w, h);
        let pdf = Document::load_mem(&bytes).unwrap();
        // Read or turned away, but never stuck and never a panic.
        let _ = read_pdf(&pdf, &|| false);
    }
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}

#[test]
fn a_page_bigger_than_word_takes_is_held_to_word_s_largest() {
    let mut doc = kiln_doc::read::read(
        b"Words.
",
        "txt",
        None,
        &|| false,
    )
    .unwrap();
    doc.page = Some(kiln_doc::PageSetup {
        width_pt: 5000.0,
        height_pt: 5000.0,
        margins_pt: [72.0; 4],
    });
    let bytes = kiln_doc::write::write(&doc, "docx").unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    zip.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(xml.contains("<w:pgSz w:w=\"31680\" w:h=\"31680\""), "{xml}");
}

/// Each text of inlines with its marks, through spans and links.
fn styled_texts(inlines: &[Inline]) -> Vec<(String, kiln_doc::Style)> {
    let mut out = Vec::new();
    for i in inlines {
        match i {
            Inline::Text { text, style } => out.push((text.clone(), *style)),
            Inline::Span { content, .. } | Inline::Link { content, .. } => {
                out.extend(styled_texts(content));
            }
            _ => {}
        }
    }
    out
}

/// Every paragraph and heading, also those in tables and lists.
fn paragraphs(blocks: &[Block]) -> Vec<&Block> {
    let mut out = Vec::new();
    for b in blocks {
        match b.plain() {
            Block::Table(t) => t
                .rows
                .iter()
                .flatten()
                .for_each(|c| out.extend(paragraphs(&c.blocks))),
            Block::List { items, .. } => items.iter().for_each(|i| out.extend(paragraphs(i))),
            Block::Paragraph { .. } | Block::Heading { .. } => out.push(b),
            _ => {}
        }
    }
    out
}

/// A part of a DOCX or ODT file, as text.
fn part_of(bytes: &[u8], name: &str) -> String {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    zip.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

#[test]
fn a_block_set_to_one_side_keeps_its_lines_in_order() {
    // A name with a line under it on the left, and two lines on the right:
    // the second of them stands on the baseline of the line under the name.
    let content = text(2, 28.0, 40.0, 50.0, "Robin Example")
        + &text(1, 8.0, 40.0, 68.0, "POTTER AND GLAZE MAKER")
        + &text(1, 8.5, 400.0, 53.0, "Asheville, NC | 555-0100")
        + &text(1, 8.5, 360.0, 67.0, "example.com | studio.example.org")
        + &body(40.0, 120.0, &[WIDE, WIDE, WIDE]);
    let doc = read(&make(&content, None));
    let text = all_text(&doc.blocks);
    let (town, site) = (
        text.find("Asheville").unwrap(),
        text.find("example.com").unwrap(),
    );
    assert!(
        town < site,
        "the first line on the right comes first: {text}"
    );
    assert!(
        text.find("POTTER").unwrap() < town,
        "the left block comes before the right: {text}"
    );
}

#[test]
fn a_line_of_two_colours_end_to_end_is_two_lines_side_by_side() {
    let content = body(40.0, 40.0, &[WIDE])
        + "0.18 0.35 0.27 rg 40 710 120 2.3 re f 0.79 0.84 0.8 rg 160 710 412 2.3 re f 0 g\n"
        + &body(40.0, 110.0, &[WIDE, WIDE]);
    let doc = read(&make(&content, None));
    let table = doc
        .blocks
        .iter()
        .find_map(|b| match b.plain() {
            Block::Table(t) => Some(t),
            _ => None,
        })
        .expect("the line is a table of one row");
    assert_eq!(table.rows.len(), 1);
    assert_eq!(table.rows[0].len(), 2);
    let looks = &table.look.as_ref().unwrap().cells[0];
    let colors: Vec<_> = looks
        .iter()
        .map(|c| c.bottom.as_ref().unwrap().color)
        .collect();
    assert_eq!(colors, [[46, 89, 69], [201, 214, 204]]);
    assert!(table.widths[0] < table.widths[1], "{:?}", table.widths);
}

#[test]
fn a_line_beside_a_heading_is_a_struck_tab_halfway_up() {
    let y = 98.0;
    let content = body(40.0, 40.0, &[WIDE, WIDE])
        + &text(2, 12.0, 40.0, y, "EDUCATION")
        + &format!(
            "0.79 0.84 0.8 rg 130 {} 442 0.75 re f 0 g\n",
            792.0 - y + 3.5
        )
        + &body(40.0, 120.0, &[WIDE, WIDE, WIDE]);
    let doc = read(&make(&content, None));
    let heading = doc
        .blocks
        .iter()
        .find(|b| plain(content_of(b)).starts_with("EDUCATION"))
        .expect("the heading");
    let texts = styled_texts(content_of(heading));
    let struck = texts
        .iter()
        .find(|(t, s)| t == "\t" && s.contains(kiln_doc::Style::STRIKE));
    assert!(struck.is_some(), "{texts:?}");
    let tabs = &heading.look().unwrap().tabs;
    assert!(
        tabs.iter().any(|t| t.leader == kiln_doc::TabLeader::Middle),
        "{tabs:?}"
    );
    // The line starts apart from the word: a plain tab takes the text there.
    assert!(
        tabs.iter()
            .any(|t| t.align == Align::Left && (t.pos_pt - 90.0).abs() < 2.0),
        "{tabs:?}"
    );
}

#[test]
fn words_on_boxes_keep_the_gap_between_the_boxes() {
    let y = 300.0;
    let boxes = format!(
        "0.91 0.94 0.92 rg 40 {b} 36 11 re f 80 {b} 36 11 re f 0 g\n",
        b = 792.0 - y - 3.0
    );
    let content = body(40.0, 100.0, &[WIDE, WIDE])
        + &boxes
        + &text(1, 7.5, 44.0, y, "Celadon")
        + &text(1, 7.5, 84.0, y, "Tenmoku")
        + &body(40.0, 340.0, &[WIDE, WIDE]);
    let doc = read(&make(&content, None));
    let block = doc
        .blocks
        .iter()
        .find(|b| plain(content_of(b)).contains("Celadon"))
        .expect("the tags");
    let looks = run_looks(content_of(block));
    assert!(
        looks.iter().filter(|l| l.shade.is_some()).count() >= 2,
        "{looks:?}"
    );
    let gap = looks
        .iter()
        .find(|l| l.shade.is_none() && l.spacing_pt.is_some())
        .expect("the space between the boxes is widened");
    assert!(gap.spacing_pt.unwrap() > 3.0, "{gap:?}");
}

#[test]
fn letter_spaced_text_keeps_its_spacing() {
    let content = body(72.0, 100.0, &[WIDE, WIDE])
        + "BT /F2 10 Tf 1.5 Tc 72 600 Td (SPACED OUT HEADING) Tj ET\n"
        + &body(72.0, 220.0, &[WIDE, WIDE]);
    let doc = read(&make(&content, None));
    let block = doc
        .blocks
        .iter()
        .find(|b| plain(content_of(b)).contains("SPACED"))
        .expect("the spaced line");
    let look = run_looks(content_of(block))[0];
    let sp = look.spacing_pt.expect("spacing kept");
    assert!((sp - 1.5).abs() <= 0.2, "{sp}");
}

#[test]
fn a_running_header_and_page_numbers_become_the_header_and_footer() {
    let pages: Vec<String> = (1..=3)
        .map(|n| {
            text(1, 10.0, 72.0, 40.0, "Annual Report")
                + &body(72.0, 100.0, &[WIDE, WIDE, WIDE, WIDE])
                + &text(1, 10.0, 303.0, 760.0, &n.to_string())
        })
        .collect();
    let refs: Vec<&str> = pages.iter().map(String::as_str).collect();
    let doc = read(&make_pages(&refs, None));
    let running = doc.running.as_deref().expect("a header and footer");
    assert_eq!(
        running.header[0].left,
        [kiln_doc::RunningBit::Text("Annual Report".into())]
    );
    assert_eq!(running.footer[0].center, [kiln_doc::RunningBit::PageNumber]);
    assert_eq!(running.first_number, 1);
    assert!(!running.first_page_plain);
    assert!(
        !all_text(&doc.blocks).contains("Annual Report"),
        "the header is not in the body"
    );
    let docx = kiln_doc::write::write(&doc, "docx").unwrap();
    assert!(part_of(&docx, "word/header1.xml").contains("Annual Report"));
    assert!(part_of(&docx, "word/footer2.xml").contains("w:instr=\" PAGE \""));
    let body_xml = part_of(&docx, "word/document.xml");
    assert!(body_xml.contains("<w:headerReference w:type=\"default\""));
    assert!(part_of(&docx, "[Content_Types].xml").contains("/word/header1.xml"));
    let odt = kiln_doc::write::write(&doc, "odt").unwrap();
    let styles = part_of(&odt, "styles.xml");
    assert!(styles.contains("<style:header>") && styles.contains("Annual Report"));
    assert!(styles.contains("<text:page-number"));
    let rtf = String::from_utf8(kiln_doc::write::write(&doc, "rtf").unwrap()).unwrap();
    assert!(rtf.contains("{\\header") && rtf.contains("Annual Report"));
    assert!(rtf.contains("{\\footer") && rtf.contains("\\fldinst  PAGE"));
}

#[test]
fn numbers_that_start_again_after_the_first_pages_are_no_page_number() {
    // Pages i and ii, then 1, 2 and 3: no one count for all of them.
    let marks = ["i", "ii", "1", "2", "3"];
    let pages: Vec<String> = marks
        .iter()
        .map(|m| body(72.0, 100.0, &[WIDE, WIDE, WIDE]) + &text(1, 10.0, 303.0, 760.0, m))
        .collect();
    let refs: Vec<&str> = pages.iter().map(String::as_str).collect();
    let doc = read(&make_pages(&refs, None));
    assert!(
        doc.running.is_none(),
        "numbers that restart are left out: {:?}",
        doc.running
    );
}

#[test]
fn columns_drawn_before_their_page_heading_are_read_after_it() {
    // The right column first, then the left, then a row of labels and values
    // across the top: read as the page shows them.
    let left = "Left column line of the record here";
    let right = "Right column line of the record too";
    let mut content = String::new();
    for k in 0..14 {
        content += &text(1, 8.0, 330.0, 150.0 + 10.0 * k as f32, right);
    }
    for k in 0..14 {
        content += &text(1, 8.0, 40.0, 142.0 + 10.0 * k as f32, left);
    }
    content += &text(1, 8.0, 420.0, 97.0, "Date Issued:");
    content += &text(1, 8.0, 480.0, 97.0, "01-JAN-2000");
    content += &text(1, 8.0, 40.0, 97.0, "Student ID:");
    content += &text(1, 8.0, 100.0, 97.0, "000000000");
    let doc = read(&make(&content, None));
    let text = all_text(&doc.blocks);
    let id = text.find("Student ID").unwrap();
    assert!(id < text.find("Left column").unwrap(), "{text}");
    assert!(
        text.rfind("Left column").unwrap() < text.find("Right column").unwrap(),
        "{text}"
    );
    assert!(text.find("000000000").unwrap() < text.find("Date Issued").unwrap());
    // The right column starts with a break to it.
    let blocks = paragraphs(&doc.blocks);
    let first_right = blocks
        .iter()
        .position(|b| plain(content_of(b)).contains("Right column"))
        .unwrap();
    assert!(
        blocks[..=first_right]
            .iter()
            .rev()
            .take(2)
            .any(|b| b.look().is_some_and(|l| l.column_break_before)),
        "{:?}",
        &blocks[first_right.saturating_sub(1)..=first_right]
    );
}

/// The floats of a document's paragraphs, in order.
fn floats(blocks: &[Block]) -> Vec<&kiln_doc::Float> {
    blocks
        .iter()
        .flat_map(|b| content_of(b).iter())
        .filter_map(|i| match i {
            Inline::Float(f) => Some(&**f),
            _ => None,
        })
        .collect()
}

#[test]
fn a_picture_behind_lines_of_text_is_set_behind_them_where_it_is() {
    let content = "q 200 0 0 200 150 400 cm /Im1 Do Q\n".to_owned()
        + &body(72.0, 220.0, &[LINE, LINE, LINE, LINE, LINE]);
    let doc = read(&make(&content, None));
    let fl = floats(&doc.blocks);
    assert_eq!(fl.len(), 1, "{:?}", doc.blocks);
    let f = fl[0];
    assert!(f.behind);
    assert!(matches!(f.content, kiln_doc::FloatContent::Picture { .. }));
    assert_eq!(
        (f.x_pt, f.y_pt, f.width_pt, f.height_pt),
        (150.0, 192.0, 200.0, 200.0)
    );
    // Word sets it from the page's corner, behind the text.
    let docx = kiln_doc::write::write(&doc, "docx").unwrap();
    let xml = part_of(&docx, "word/document.xml");
    assert!(xml.contains("behindDoc=\"1\""), "{xml}");
    assert!(
        xml.contains("<wp:positionV relativeFrom=\"page\"><wp:posOffset>2438400</wp:posOffset>")
    );
    // The text still flows.
    assert!(all_text(&doc.blocks).contains("Stoneware"));
}

#[test]
fn a_line_slanted_across_the_page_is_a_box_turned_as_it_is() {
    let mut content = body(72.0, 100.0, &[WIDE; 10]);
    content += "BT /F1 20 Tf 0.791 -0.612 0.612 0.791 200 500 Tm (Copy of Transcript) Tj ET\n";
    let doc = read(&make(&content, None));
    let fl = floats(&doc.blocks);
    assert_eq!(fl.len(), 1, "{:?}", doc.blocks);
    let f = fl[0];
    assert!((f.turn_deg - 37.7).abs() < 1.0, "{}", f.turn_deg);
    let kiln_doc::FloatContent::Text(blocks) = &f.content else {
        panic!("{:?}", f.content)
    };
    assert_eq!(all_text(blocks).trim_end_matches("|"), "Copy of Transcript");
    // Not read into the text of the page.
    assert_eq!(all_text(&doc.blocks).matches("Transcript").count(), 0);
    let docx = kiln_doc::write::write(&doc, "docx").unwrap();
    assert!(part_of(&docx, "word/document.xml").contains("<a:xfrm rot=\"22"));
    let rtf = String::from_utf8(kiln_doc::write::write(&doc, "rtf").unwrap()).unwrap();
    assert!(
        rtf.contains(r"{\sn gtextUNICODE}{\sv Copy of Transcript}"),
        "{rtf}"
    );
    let odt = kiln_doc::write::write(&doc, "odt").unwrap();
    assert!(part_of(&odt, "content.xml").contains("draw:transform=\"rotate (-0.6"));
}

/// Three columns of running text side by side, each its own lines.
fn three_columns() -> String {
    let mut content = String::new();
    for (c, x) in [36.0f32, 220.0, 404.0].into_iter().enumerate() {
        for k in 0..12 {
            content += &text(
                1,
                9.0,
                x,
                100.0 + 11.0 * k as f32,
                &format!("Column {c} line {k} of the terms"),
            );
        }
    }
    content
}

#[test]
fn a_page_of_three_columns_is_set_as_a_box_for_each_where_it_is() {
    let doc = read(&make(&three_columns(), None));
    let fl = floats(&doc.blocks);
    assert_eq!(fl.len(), 3, "{:?}", doc.blocks);
    for (f, x) in fl.iter().zip([36.0, 220.0, 404.0]) {
        assert_eq!(f.x_pt, x);
        let kiln_doc::FloatContent::Text(blocks) = &f.content else {
            panic!("{:?}", f.content)
        };
        let t = all_text(blocks);
        assert!(t.contains("line 0") && t.contains("line 11"), "{t}");
    }
    // Nothing else on the page flows.
    assert_eq!(paragraphs(&doc.blocks).len(), 1);
    let docx = kiln_doc::write::write(&doc, "docx").unwrap();
    let xml = part_of(&docx, "word/document.xml");
    assert_eq!(xml.matches("<w:txbxContent>").count(), 3);
    assert!(xml.contains("<wp:positionH relativeFrom=\"page\"><wp:posOffset>457200</wp:posOffset>"));
    let odt = kiln_doc::write::write(&doc, "odt").unwrap();
    let content = part_of(&odt, "content.xml");
    assert_eq!(content.matches("<draw:text-box").count(), 3);
    assert!(content.contains("style:vertical-rel=\"page\""));
    let rtf = String::from_utf8(kiln_doc::write::write(&doc, "rtf").unwrap()).unwrap();
    assert_eq!(rtf.matches(r"{\shptxt").count(), 3);
    assert!(rtf.contains(r"\shpleft720"));
    // Formats that can't place them keep the text.
    let txt = String::from_utf8(kiln_doc::write::write(&doc, "txt").unwrap()).unwrap();
    assert!(txt.contains("Column 2 line 11 of the terms"), "{txt}");
    // Each box's text stands apart from the next.
    assert!(!txt.contains("termsColumn"), "{txt}");
}

#[test]
fn two_columns_still_flow() {
    let mut content = String::new();
    for (c, x) in [36.0f32, 320.0].into_iter().enumerate() {
        for k in 0..14 {
            content += &text(
                1,
                9.0,
                x,
                100.0 + 11.0 * k as f32,
                &format!("Column {c} line {k} of the terms here"),
            );
        }
    }
    let doc = read(&make(&content, None));
    assert!(floats(&doc.blocks).is_empty());
}

#[test]
fn a_picture_at_one_place_on_every_page_is_set_there_on_each() {
    let page = body(72.0, 100.0, &[LINE, LINE]) + "q 100 0 0 30 400 40 cm /Im1 Do Q\n";
    let doc = read(&make_pages(&[&page, &page, &page], None));
    let fl = floats(&doc.blocks);
    assert_eq!(fl.len(), 3, "{:?}", doc.blocks);
    assert!(fl
        .iter()
        .all(|f| (f.x_pt, f.y_pt) == (400.0, 722.0) && !f.behind));
    // A format that can't place them leaves out what is on every page.
    let md = String::from_utf8(kiln_doc::write::write(&doc, "md").unwrap()).unwrap();
    assert!(!md.contains("!["), "{md}");
}

#[test]
fn a_heading_drawn_after_the_text_below_it_is_read_first() {
    let mut content = body(72.0, 160.0, &[LINE, LINE, LINE]);
    content += &text(1, 8.0, 72.0, 97.0, "Student ID:");
    content += &text(1, 8.0, 130.0, 97.0, "000000000");
    let text = all_text(&read(&make(&content, None)).blocks);
    assert!(
        text.find("000000000").unwrap() < text.find("Stoneware").unwrap(),
        "{text}"
    );
}

#[test]
fn a_value_drawn_a_space_from_its_label_is_one_line_with_it() {
    let mut content = body(72.0, 160.0, &[LINE, LINE, LINE]);
    // "Date Issued:" in 8 pt Helvetica is about 46 points wide.
    content += &text(1, 8.0, 300.0, 120.0, "01-JAN-2000");
    content += &text(1, 8.0, 252.0, 120.0, "Date Issued:");
    // A value drawn a little lower than its label.
    content += &text(1, 8.0, 252.0, 135.0, "Level:");
    content += &text(1, 8.0, 275.5, 137.9, "Undergraduate");
    let doc = read(&make(&content, None));
    let lines: Vec<String> = paragraphs(&doc.blocks)
        .iter()
        .map(|b| plain(content_of(b)))
        .collect();
    assert!(
        lines.iter().any(|l| l.contains("Date Issued: 01-JAN-2000")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("Level: Undergraduate")),
        "{lines:?}"
    );
}

#[test]
fn floats_of_a_page_that_flows_on_are_in_its_first_paragraph() {
    // Full pages, each a few paragraphs, with a logo at one place on each.
    let mut page = "q 100 0 0 30 400 740 cm /Im1 Do Q\n".to_owned();
    let mut y = 80.0;
    while y < 700.0 {
        page += &body(72.0, y, &[WIDE, WIDE, WIDE, "and the end of it."]);
        y += 4.0 * 14.0 + 14.0;
    }
    let doc = read(&make_pages(&[&page, &page, &page], None));
    let blocks = paragraphs(&doc.blocks);
    let with_floats: Vec<&&Block> = blocks
        .iter()
        .filter(|b| content_of(b).iter().any(|i| matches!(i, Inline::Float(_))))
        .collect();
    assert_eq!(with_floats.len(), 3);
    // Only the first page's are a line of their own; the others start the
    // page's first paragraph, so they are on that page.
    let alone = with_floats
        .iter()
        .filter(|b| plain(content_of(b)).trim().is_empty())
        .count();
    assert_eq!(alone, 1, "{with_floats:?}");
}

#[test]
fn a_footer_drawn_before_its_column_leaves_the_columns_whole() {
    let left = "Left column line of the record here";
    let right = "Right column line of the record too";
    let mut content = text(1, 8.0, 40.0, 740.0, "Footer note");
    for k in 0..14 {
        content += &text(1, 8.0, 40.0, 150.0 + 10.0 * k as f32, left);
    }
    for k in 0..14 {
        content += &text(1, 8.0, 330.0, 150.0 + 10.0 * k as f32, right);
    }
    let text = all_text(&read(&make(&content, None)).blocks);
    assert!(
        text.rfind("Left column").unwrap() < text.find("Right column").unwrap(),
        "{text}"
    );
}

#[test]
fn a_strip_on_every_page_with_a_line_over_it_goes_behind_the_line() {
    // A letterhead strip, with one row of labels drawn over its foot.
    let page = "q 400 0 0 40 60 700 cm /Im1 Do Q\n".to_owned()
        + &text(1, 8.0, 72.0, 88.0, "Student ID: 000000000")
        + &body(72.0, 160.0, &[LINE, LINE]);
    let doc = read(&make_pages(&[&page, &page, &page], None));
    let fl = floats(&doc.blocks);
    assert_eq!(fl.len(), 3, "{:?}", doc.blocks);
    assert!(fl.iter().all(|f| f.behind && f.repeats));
    assert!(all_text(&doc.blocks).contains("Student ID"));
}

/// Rows of a transcript printed in Courier at 7.5 pt, each character 4.5 pt
/// wide, from `y`.
fn courier(y: f32, rows: &[&str]) -> String {
    rows.iter()
        .enumerate()
        .map(|(i, r)| text(3, 7.5, 40.0, y + 7.5 * i as f32, r))
        .collect()
}

#[test]
fn fixed_width_rows_keep_their_runs_of_spaces() {
    let mut content = courier(
        100.0,
        &[
            "ABCD 1000  M   Ceramics and Glazes I",
            "ABCD 2000  M   Kiln Firing and Temperatures I",
            "EFGH 1000  M   Pottery Wheel One",
        ],
    );
    // A row drawn in pieces, at the places of its characters.
    content += &text(3, 7.5, 40.0, 122.5, "ABCD 3000");
    content += &text(3, 7.5, 40.0 + 11.0 * 4.5, 122.5, "M");
    content += &text(
        3,
        7.5,
        40.0 + 15.0 * 4.5,
        122.5,
        "Intro Clay and Throwing Forms",
    );
    // Rows of numbers alone in it keep theirs too.
    content += &courier(130.0, &["0001   12   3.50"]);
    // Text set in a font whose letters are not all as wide keeps one space,
    // even where the gap is two digits wide.
    content += &text(1, 11.0, 72.0, 200.0, "Total");
    content += &text(1, 11.0, 72.0 + 24.5 + 14.0, 200.0, "due");
    content += &text(1, 11.0, 72.0, 220.0, "2024");
    content += &text(1, 11.0, 72.0 + 24.5 + 14.0, 220.0, "2025");
    let doc = read(&make(&content, None));
    let t = all_text(&doc.blocks);
    assert!(t.contains("ABCD 1000  M   Ceramics and Glazes I"), "{t}");
    assert!(t.contains("ABCD 2000  M   Kiln Firing"), "{t}");
    assert!(t.contains("ABCD 3000  M   Intro Clay and"), "{t}");
    assert!(t.contains("0001   12   3.50"), "{t}");
    assert!(t.contains("Total due") && t.contains("2024 2025"), "{t}");
}

#[test]
fn a_row_of_underscores_is_a_line_of_its_own() {
    let content = courier(
        100.0,
        &[
            "Comments:",
            "_________________________________________________________________",
            "Comments Continued:",
            "tumultuous time, not necessarily the student's",
        ],
    );
    let doc = read(&make(&content, None));
    let paras: Vec<String> = paragraphs(&doc.blocks)
        .iter()
        .map(|b| plain(content_of(b)))
        .collect();
    assert!(
        paras.iter().any(|p| p.trim() == "_".repeat(65)),
        "{paras:?}"
    );
    assert!(
        paras.iter().any(|p| p.starts_with("Comments Continued:")),
        "{paras:?}"
    );
}

#[test]
fn rows_whose_pieces_share_no_column_are_not_a_table() {
    // A page's number at the right, above the heads of a column at the left.
    let mut content = text(1, 10.0, 480.0, 100.0, "Page:");
    content += &text(1, 10.0, 540.0, 100.0, "2");
    for (x, head) in [
        (72.0, "SUBJ"),
        (150.0, "TITLE"),
        (300.0, "CRED"),
        (400.0, "PTS"),
    ] {
        content += &text(1, 10.0, x, 114.0, head);
    }
    content += &body(72.0, 140.0, &[LINE, LINE, LINE]);
    let doc = read(&make(&content, None));
    assert!(
        !doc.blocks
            .iter()
            .any(|b| matches!(b.plain(), Block::Table(_))),
        "{:?}",
        doc.blocks
    );
    let t = all_text(&doc.blocks);
    assert!(t.contains("Page:") && t.contains("SUBJ"), "{t}");
}

#[test]
fn the_right_column_starts_as_far_down_as_in_the_pdf() {
    // The right column's first line is 18 points below the left's.
    let left = "Left column line of the record here";
    let right = "Right column line of the record too, which runs on further";
    let mut content = text(1, 8.0, 40.0, 97.0, "Student ID: 000000000");
    // A picture in the left column, below its lines.
    content += "q 100 0 0 40 40 352 cm /Im1 Do Q
";
    for k in 0..14 {
        content += &text(1, 8.0, 40.0, 142.0 + 10.0 * k as f32, left);
    }
    for k in 0..10 {
        content += &text(1, 8.0, 330.0, 160.0 + 10.0 * k as f32, right);
    }
    let doc = read(&make(&content, None));
    let blocks = paragraphs(&doc.blocks);
    let first = |s: &str| {
        blocks
            .iter()
            .find(|b| plain(content_of(b)).contains(s))
            .and_then(|b| b.look())
            .unwrap()
            .clone()
    };
    let (l, r) = (first("Left column"), first("Right column"));
    assert!(r.column_break_before, "{r:?}");
    let (a, b) = (
        l.space_before_pt.unwrap_or(0.0),
        r.space_before_pt.unwrap_or(0.0),
    );
    assert!((b - a - 18.0).abs() <= 1.0, "{a} {b}");
    // The text and the picture are in one part of the page in two columns.
    let parts: Vec<_> = doc
        .blocks
        .iter()
        .filter_map(|b| b.look().and_then(|l| l.columns))
        .filter(|c| c.0 == 2)
        .collect();
    assert_eq!(parts.len(), 1, "{parts:?}");
}

#[test]
fn an_odt_tab_stop_is_placed_from_the_paragraph_s_indent() {
    let para = |indent: f32, tab: f32, text: &str| Block::Styled {
        look: Box::new(BlockLook {
            indent_left_pt: Some(indent),
            tabs: vec![kiln_doc::model::TabStop {
                pos_pt: tab,
                align: Align::Left,
                leader: kiln_doc::model::TabLeader::None,
            }],
            ..BlockLook::default()
        }),
        block: Box::new(Block::Paragraph {
            content: vec![Inline::Text {
                text: text.to_owned(),
                style: kiln_doc::Style::default(),
            }],
            align: Align::Left,
        }),
    };
    let doc = kiln_doc::Document {
        blocks: vec![
            para(36.0, 203.0, "QPts:	64.00"),
            para(-10.5, 522.5, "Studio	May 2023"),
            para(30.0, 5.0, "	A tab before the indent"),
        ],
        ..kiln_doc::Document::default()
    };
    let odt = kiln_doc::write::write(&doc, "odt").unwrap();
    let content = part_of(&odt, "content.xml");
    for at in ["167pt", "533pt", "-25pt"] {
        assert!(
            content.contains(&format!("style:position=\"{at}\"")),
            "{at} {content}"
        );
    }
}

#[test]
fn an_odt_line_of_underscores_takes_the_font_s_height() {
    // LibreOffice cuts off what hangs below a line of fixed height.
    let para = |text: &str| Block::Styled {
        look: Box::new(BlockLook {
            line_pt: Some(7.25),
            ..BlockLook::default()
        }),
        block: Box::new(Block::Paragraph {
            content: vec![Inline::Text {
                text: text.to_owned(),
                style: kiln_doc::Style::default(),
            }],
            align: Align::Left,
        }),
    };
    let doc = kiln_doc::Document {
        blocks: vec![para(&"_".repeat(65)), para("Comments Continued:")],
        ..kiln_doc::Document::default()
    };
    let odt = kiln_doc::write::write(&doc, "odt").unwrap();
    let content = part_of(&odt, "content.xml");
    assert_eq!(
        content.matches("fo:line-height=\"7.25pt\"").count(),
        1,
        "{content}"
    );
}
