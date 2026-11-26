//! Gaps found in review: text boxes, continued lists, legacy RTF lists, SVG
//! pictures and damaged picture entries.

#![allow(clippy::field_reassign_with_default)]

mod common;

use common::{para, text, tiny_png};
use kiln_doc::media::replace_svgs;
use kiln_doc::model::{Align, Block, Document, Inline, NumStyle};
use kiln_doc::read::read;
use kiln_doc::write::write;
use kiln_doc::zipped::Writer;

fn no_cancel() -> bool {
    false
}

fn read_ext(bytes: &[u8], ext: &str) -> Document {
    read(bytes, ext, None, &no_cancel).unwrap()
}

fn plain(inlines: &[Inline]) -> String {
    inlines
        .iter()
        .map(|i| match i {
            Inline::Text { text, .. } => text.clone(),
            Inline::Link { content, .. } => plain(content),
            Inline::Image { alt, .. } => alt.clone(),
            _ => String::new(),
        })
        .collect()
}

/// The text of the top-level paragraphs and headings, joined with `|`.
fn flat(blocks: &[Block]) -> String {
    let mut out = Vec::new();
    for b in blocks {
        match b {
            Block::Heading { content, .. } | Block::Paragraph { content, .. } => {
                out.push(plain(content));
            }
            _ => {}
        }
    }
    out.join("|")
}

const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20"/></svg>"#;

// ---- DOCX ----

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

fn docx(body: &str, extra: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut zip = Writer::new();
    zip.deflated(
        "_rels/.rels",
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/officeDocument" Target="word/document.xml"/></Relationships>"#
        )
        .as_bytes(),
    );
    zip.deflated(
        "word/document.xml",
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="{W}" xmlns:r="{R}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><w:body>{body}</w:body></w:document>"#
        )
        .as_bytes(),
    );
    for (name, data) in extra {
        zip.deflated(name, data);
    }
    zip.finish()
}

fn wp(s: &str) -> String {
    format!("<w:p><w:r><w:t>{s}</w:t></w:r></w:p>")
}

#[test]
fn docx_text_box_text_is_kept() {
    // A box with a modern shape and a legacy copy of it: the text must come
    // out once. A second box is a plain VML text box. Both follow the
    // paragraph that anchors them.
    let modern = format!(
        r#"<w:p><w:r><w:t>anchor one</w:t></w:r><w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor><wp:docPr id="1" name="Box"/><a:graphic><a:graphicData><wps:wsp><wps:txbx><w:txbxContent>{}{}</w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice><mc:Fallback><w:pict><v:shape><v:textbox><w:txbxContent>{}{}</w:txbxContent></v:textbox></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p>"#,
        wp("box a1"),
        wp("box a2"),
        wp("box a1"),
        wp("box a2"),
    );
    let legacy = format!(
        r#"<w:p><w:r><w:t>anchor two</w:t></w:r><w:r><w:pict><v:shape><v:textbox><w:txbxContent>{}</w:txbxContent></v:textbox></v:shape></w:pict></w:r></w:p>"#,
        wp("box b")
    );
    let body = format!("{}{modern}{legacy}{}", wp("first"), wp("last"));
    let doc = read_ext(&docx(&body, &[]), "docx");
    assert_eq!(
        flat(&doc.blocks),
        "first|anchor one|box a1|box a2|anchor two|box b|last"
    );
}

#[test]
fn docx_nested_text_boxes_are_read() {
    let mut inner = wp("deepest");
    for n in (0..20).rev() {
        inner = format!(
            r#"<w:p><w:r><w:t>level {n}</w:t></w:r><w:r><w:pict><v:shape><v:textbox><w:txbxContent>{inner}</w:txbxContent></v:textbox></v:shape></w:pict></w:r></w:p>"#
        );
    }
    let doc = read_ext(&docx(&inner, &[]), "docx");
    let text = flat(&doc.blocks);
    assert!(text.starts_with("level 0|level 1|level 2|"), "{text}");
    assert!(text.ends_with("level 19|deepest"), "{text}");
}

fn corrupt_entry(zip: &mut [u8], name: &str) {
    let at = zip
        .windows(name.len())
        .position(|w| w == name.as_bytes())
        .expect("entry name");
    let extra = u16::from_le_bytes([zip[at - 2], zip[at - 1]]) as usize;
    // The local header ends with the name length, the extra length, then
    // the name and the extra bytes: the data follows.
    let start = at + name.len() + extra;
    for b in &mut zip[start..start + 6] {
        *b = 0xFF;
    }
}

#[test]
fn damaged_picture_entry_drops_picture_keeps_alt_docx() {
    let body = r#"<w:p><w:r><w:t>before </w:t></w:r><w:r><w:drawing><wp:inline><wp:extent cx="1270000" cy="635000"/><wp:docPr id="1" name="P" descr="red square"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rId5"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p><w:p><w:r><w:t>after</w:t></w:r></w:p>"#;
    let rels = format!(
        r#"<Relationships xmlns="{RELS}"><Relationship Id="rId5" Type="{R}/image" Target="media/pic.png"/></Relationships>"#
    );
    let mut bytes = docx(
        body,
        &[
            ("word/_rels/document.xml.rels", rels.into_bytes()),
            ("word/media/pic.png", tiny_png()),
        ],
    );
    // The good file reads with its picture.
    assert_eq!(read_ext(&bytes, "docx").media.items().len(), 1);
    corrupt_entry(&mut bytes, "word/media/pic.png");
    let doc = read_ext(&bytes, "docx");
    assert!(doc.media.items().is_empty());
    assert_eq!(flat(&doc.blocks), "before red square|after");
}

// ---- ODT ----

const NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0" xmlns:xlink="http://www.w3.org/1999/xlink""#;

fn odt(auto: &str, body: &str, extra: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let content = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><office:document-content {NS} office:version="1.3"><office:automatic-styles>{auto}</office:automatic-styles><office:body><office:text>{body}</office:text></office:body></office:document-content>"#
    );
    let mut zip = Writer::new();
    zip.stored("mimetype", b"application/vnd.oasis.opendocument.text");
    zip.deflated("content.xml", content.as_bytes());
    for (name, data) in extra {
        zip.deflated(name, data);
    }
    zip.finish()
}

fn tp(s: &str) -> String {
    format!("<text:p>{s}</text:p>")
}

#[test]
fn odt_text_box_text_is_kept() {
    let frame = |inner: &str| {
        format!(
            r#"<draw:frame draw:name="Box" text:anchor-type="paragraph" svg:width="2in" svg:height="1in"><draw:text-box>{inner}</draw:text-box></draw:frame>"#
        )
    };
    let body = format!(
        "{}{}{}{}",
        tp("first"),
        tp(&format!(
            "anchor one{}",
            frame(&format!("{}{}", tp("box a1"), tp("box a2")))
        )),
        // A frame that sits between paragraphs.
        frame(&tp("box b")),
        tp("last"),
    );
    let doc = read_ext(&odt("", &body, &[]), "odt");
    assert_eq!(
        flat(&doc.blocks),
        "first|anchor one|box a1|box a2|box b|last"
    );
}

#[test]
fn odt_nested_text_boxes_are_read() {
    let mut inner = tp("deepest");
    for n in (0..40).rev() {
        inner = tp(&format!(
            "level {n}<draw:frame><draw:text-box>{inner}</draw:text-box></draw:frame>"
        ));
    }
    let doc = read_ext(&odt("", &inner, &[]), "odt");
    let text = flat(&doc.blocks);
    assert!(text.starts_with("level 0|level 1|"), "{text}");
    assert!(text.ends_with("level 39|deepest"), "{text}");
}

const NUMBERED: &str = r#"<text:list-style style:name="L1"><text:list-level-style-number text:level="1" style:num-format="1"/></text:list-style><text:list-style style:name="L2"><text:list-level-style-number text:level="1" style:num-format="a"/></text:list-style>"#;

fn item(s: &str) -> String {
    format!("<text:list-item>{}</text:list-item>", tp(s))
}

fn ordered_start(b: &Block) -> Option<u32> {
    match b {
        Block::List {
            ordered: Some(o), ..
        } => Some(o.start),
        _ => None,
    }
}

#[test]
fn odt_continue_numbering_continues() {
    let body = format!(
        r#"<text:list text:style-name="L1">{}{}</text:list>{}<text:list text:style-name="L1" text:continue-numbering="true">{}{}{}</text:list>{}<text:list text:style-name="L1">{}</text:list>{}<text:list text:style-name="L2" text:continue-numbering="true">{}</text:list>"#,
        item("one"),
        item("two"),
        tp("between"),
        item("three"),
        item("four"),
        item("five"),
        tp("between again"),
        item("restart"),
        tp("and again"),
        item("other style"),
    );
    let doc = read_ext(&odt(NUMBERED, &body, &[]), "odt");
    let lists: Vec<&Block> = doc
        .blocks
        .iter()
        .filter(|b| matches!(b, Block::List { .. }))
        .collect();
    let starts: Vec<Option<u32>> = lists.iter().map(|b| ordered_start(b)).collect();
    // Continued from two items; a plain list restarts; a list of another
    // style has nothing to continue from.
    assert_eq!(starts, vec![Some(1), Some(3), Some(1), Some(1)]);
    assert!(matches!(
        lists[1],
        Block::List { ordered: Some(o), .. } if o.style == NumStyle::Decimal
    ));
}

#[test]
fn odt_continue_list_by_id_continues() {
    let body = format!(
        r#"<text:list text:style-name="L1" xml:id="list1">{}{}</text:list><text:list text:style-name="L2" xml:id="other">{}</text:list><text:list text:style-name="L1" text:continue-list="list1">{}</text:list>"#,
        item("one"),
        item("two"),
        item("x"),
        item("three"),
    );
    let doc = read_ext(&odt(NUMBERED, &body, &[]), "odt");
    let starts: Vec<Option<u32>> = doc.blocks.iter().map(ordered_start).collect();
    assert_eq!(starts, vec![Some(1), Some(1), Some(3)]);
}

#[test]
fn damaged_picture_entry_drops_picture_keeps_alt_odt() {
    let body = format!(
        "{}{}",
        tp(
            r#"<draw:frame svg:width="1in" svg:height="1in"><draw:image xlink:href="Pictures/a.png"/><svg:desc>blue circle</svg:desc></draw:frame>"#
        ),
        tp("after"),
    );
    let mut bytes = odt("", &body, &[("Pictures/a.png", tiny_png())]);
    assert_eq!(read_ext(&bytes, "odt").media.items().len(), 1);
    corrupt_entry(&mut bytes, "Pictures/a.png");
    let doc = read_ext(&bytes, "odt");
    assert!(doc.media.items().is_empty());
    assert_eq!(flat(&doc.blocks), "blue circle|after");
}

// ---- EPUB ----

#[test]
fn damaged_picture_entry_drops_picture_keeps_alt_epub() {
    let mut zip = Writer::new();
    zip.stored("mimetype", b"application/epub+zip");
    zip.deflated(
        "META-INF/container.xml",
        br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
    );
    zip.deflated(
        "OEBPS/content.opf",
        br#"<?xml version="1.0"?><package version="3.0" xmlns="http://www.idpf.org/2007/opf" xmlns:dc="http://purl.org/dc/elements/1.1/"><metadata><dc:title>T</dc:title><dc:language>en</dc:language></metadata><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="a"/></spine></package>"#,
    );
    zip.deflated(
        "OEBPS/a.xhtml",
        br#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>x</title></head><body><p>before <img src="pic.png" alt="green star"/> after</p></body></html>"#,
    );
    zip.deflated("OEBPS/pic.png", &tiny_png());
    let mut bytes = zip.finish();
    assert_eq!(read_ext(&bytes, "epub").media.items().len(), 1);
    corrupt_entry(&mut bytes, "OEBPS/pic.png");
    let doc = read_ext(&bytes, "epub");
    assert!(doc.media.items().is_empty());
    assert!(flat(&doc.blocks).contains("green star"), "{:?}", doc.blocks);
}

// ---- RTF ----

fn list_text(b: &Block) -> Vec<String> {
    match b {
        Block::List { items, .. } => items.iter().map(|i| flat(i)).collect(),
        _ => Vec::new(),
    }
}

#[test]
fn rtf_legacy_pn_list_is_a_list() {
    let rtf = br"{\rtf1\ansi\deff0{\fonttbl{\f0 Arial;}}
\pard{\pntext\f0\'b7\tab}{\*\pn\pnlvlblt\pnf0\pnindent360{\pntxtb\'b7}}\fi-360\li360 apple\par
\pard{\pntext\f0\'b7\tab}{\*\pn\pnlvlblt\pnf0\pnindent360{\pntxtb\'b7}}\fi-360\li360 banana\par
\pard\plain between\par
\pard{\pntext\f0 3.\tab}{\*\pn\pnlvlbody\pnindent360\pnstart3\pndec{\pntxta.}}\fi-360\li360 three\par
\pard{\pntext\f0 4.\tab}{\*\pn\pnlvlbody\pnindent360\pnstart3\pndec{\pntxta.}}\fi-360\li360 four\par
\pard after\par
\pard{\pntext\f0 7.\tab}\fi-360\li360 seven\par
\pard{\pntext\f0 8.\tab}\fi-360\li360 eight\par
}";
    let doc = read_ext(rtf, "rtf");
    assert_eq!(doc.blocks.len(), 5, "{:#?}", doc.blocks);
    assert!(matches!(&doc.blocks[0], Block::List { ordered: None, .. }));
    assert_eq!(list_text(&doc.blocks[0]), ["apple", "banana"]);
    assert_eq!(flat(&doc.blocks[1..2]), "between");
    assert_eq!(ordered_start(&doc.blocks[2]), Some(3));
    assert_eq!(list_text(&doc.blocks[2]), ["three", "four"]);
    assert_eq!(flat(&doc.blocks[3..4]), "after");
    // A number in a bare `\pntext` starts a numbered list.
    assert_eq!(ordered_start(&doc.blocks[4]), Some(7));
    assert_eq!(list_text(&doc.blocks[4]), ["seven", "eight"]);
}

#[test]
fn rtf_modern_list_wins_over_pn() {
    let rtf = br"{\rtf1\ansi\deff0{\fonttbl{\f0 Arial;}}{\*\listtable{\list\listid1{\listlevel\levelnfc23}}}{\*\listoverridetable{\listoverride\listid1\ls1}}
\pard\ls1\ilvl0{\pntext\f0\'b7\tab}{\*\pn\pnlvlbody\pndec}modern\par
}";
    let doc = read_ext(rtf, "rtf");
    assert!(matches!(&doc.blocks[0], Block::List { ordered: None, .. }));
}

// ---- SVG ----

fn svg_doc() -> Document {
    let mut doc = Document::default();
    let id = doc.media.add("image/svg+xml", SVG.to_vec(), "image1.svg");
    doc.blocks = vec![Block::Paragraph {
        content: vec![
            text("see "),
            Inline::Image {
                media: id,
                alt: "a black bar".to_string(),
                width_pt: None,
                height_pt: None,
            },
        ],
        align: Align::Left,
    }];
    doc
}

#[test]
fn svg_written_to_odt_natively() {
    let bytes = write(&svg_doc(), "odt").unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
    let names: Vec<String> = zip.file_names().map(str::to_string).collect();
    assert!(
        names.iter().any(|n| n == "Pictures/image1.svg"),
        "{names:?}"
    );
    let mut manifest = String::new();
    std::io::Read::read_to_string(
        &mut zip.by_name("META-INF/manifest.xml").unwrap(),
        &mut manifest,
    )
    .unwrap();
    assert!(manifest.contains(
        r#"manifest:full-path="Pictures/image1.svg" manifest:media-type="image/svg+xml""#
    ));
    let back = read_ext(&bytes, "odt");
    assert_eq!(back.media.items().len(), 1);
    assert_eq!(back.media.items()[0].mime, "image/svg+xml");
    assert_eq!(back.media.items()[0].bytes, SVG);
    let Block::Paragraph { content, .. } = &back.blocks[0] else {
        panic!()
    };
    assert!(matches!(&content[1], Inline::Image { alt, .. } if alt == "a black bar"));
}

#[test]
fn svg_is_dropped_by_docx_and_rtf_writers_keeping_alt() {
    for ext in ["docx", "rtf"] {
        let bytes = write(&svg_doc(), ext).unwrap();
        let back = read_ext(&bytes, ext);
        assert!(back.media.items().is_empty(), "{ext}");
        assert_eq!(flat(&back.blocks), "see a black bar", "{ext}");
    }
}

#[test]
fn replace_svgs_swaps_and_drops() {
    let mut doc = Document::default();
    let good = doc.media.add("image/svg+xml", SVG.to_vec(), "image1.svg");
    let bad_svg =
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="5" height="5"><!-- bad --></svg>"#;
    let bad = doc
        .media
        .add("image/svg+xml", bad_svg.to_vec(), "image2.svg");
    let keep = doc.media.add("image/png", tiny_png(), "image3.png");
    let img = |media, alt: &str| Inline::Image {
        media,
        alt: alt.to_string(),
        width_pt: Some(10.0),
        height_pt: None,
    };
    doc.blocks = vec![
        Block::Paragraph {
            content: vec![
                img(good, "good"),
                text(" "),
                img(bad, "bad one"),
                img(keep, "png"),
            ],
            align: Align::Left,
        },
        Block::List {
            ordered: None,
            items: vec![vec![Block::Paragraph {
                content: vec![img(bad, "")],
                align: Align::Left,
            }]],
        },
        para("end"),
    ];
    let png = tiny_png();
    let stub = |svg: &[u8]| -> Option<(String, Vec<u8>)> {
        String::from_utf8_lossy(svg)
            .contains("width=\"40\"")
            .then(|| ("image/png".to_string(), png.clone()))
    };
    replace_svgs(&mut doc, &stub);
    // The PNG that the stub made is the PNG that was already there: one item.
    assert_eq!(doc.media.items().len(), 1);
    assert!(doc.media.items().iter().all(|i| i.mime == "image/png"));
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!()
    };
    let id = doc.media.items()[0].id;
    assert!(
        matches!(&content[0], Inline::Image { media, alt, width_pt, .. }
        if *media == id && alt == "good" && *width_pt == Some(10.0))
    );
    assert!(matches!(&content[2], Inline::Text { text, .. } if text == "bad one"));
    assert!(matches!(&content[3], Inline::Image { media, .. } if *media == id));
    // A dropped picture with no alt text leaves nothing behind.
    let Block::List { items, .. } = &doc.blocks[1] else {
        panic!()
    };
    let Block::Paragraph { content, .. } = &items[0][0] else {
        panic!()
    };
    assert!(content.is_empty());
}

#[test]
fn a_stand_in_title_is_metadata_and_never_shown() {
    let mut doc = Document::default();
    doc.meta.title = Some("report-final".to_string());
    doc.meta.title_is_fallback = true;
    doc.blocks = vec![para("Body words.")];

    // Markdown has no front matter for it.
    let md = String::from_utf8(write(&doc, "md").unwrap()).unwrap();
    assert!(!md.contains("report-final") && !md.contains("---"), "{md}");
    // HTML keeps it in the title element, and shows no heading.
    let html = String::from_utf8(write(&doc, "html").unwrap()).unwrap();
    assert!(html.contains("<title>report-final</title>"), "{html}");
    assert!(!html.contains("<h1"), "{html}");
    // The EPUB states it as its title and begins with the text.
    let epub = write(&doc, "epub").unwrap();
    let mut archive = kiln_doc::zipped::Archive::open(&epub).unwrap();
    let names = archive.names();
    let opf = names.iter().find(|n| n.ends_with(".opf")).unwrap();
    let opf = String::from_utf8(archive.read(opf).unwrap().unwrap()).unwrap();
    assert!(opf.contains("<dc:title>report-final</dc:title>"), "{opf}");
    // The contents list needs a label, and names the book; the chapters
    // hold only the text.
    for name in names
        .iter()
        .filter(|n| n.ends_with(".xhtml") && !n.ends_with("nav.xhtml"))
    {
        let page = String::from_utf8(archive.read(name).unwrap().unwrap()).unwrap();
        let body = &page[page.find("<body").unwrap()..];
        assert!(!body.contains("report-final"), "{name}: {page}");
    }

    // A title the source gave still shows.
    doc.meta.title_is_fallback = false;
    let md = String::from_utf8(write(&doc, "md").unwrap()).unwrap();
    assert!(md.contains("title: "), "{md}");
}
