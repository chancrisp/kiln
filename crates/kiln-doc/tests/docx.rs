//! Tests of the DOCX reader and writer.

#![allow(clippy::field_reassign_with_default)]

mod common;

use std::path::PathBuf;

use common::{everything, para, text, tiny_png};
use kiln_doc::limits::{MAX_BLOCKS, MAX_TABLE_CELLS};
use kiln_doc::model::{Align, Block, Document, Inline, Style};
use kiln_doc::normalise::normalise;
use kiln_doc::read::read;
use kiln_doc::write::docx::paper_for_locale;
use kiln_doc::write::write;
use kiln_doc::zipped::{Archive, Writer};
use kiln_doc::Error;

fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn no_cancel() -> bool {
    false
}

fn read_docx(bytes: &[u8]) -> Document {
    read(bytes, "docx", None, &no_cancel).unwrap()
}

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

/// A package with the given body XML and optional extra parts.
fn package(body: &str, extra: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = Writer::new();
    zip.deflated(
        "[Content_Types].xml",
        br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#,
    );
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
            r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="{W}" xmlns:r="{R}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><w:body>{body}</w:body></w:document>"#
        )
        .as_bytes(),
    );
    for (name, data) in extra {
        zip.deflated(name, data.as_bytes());
    }
    zip.finish()
}

/// Copies every part of `bytes` into a new package, replacing or adding the
/// parts in `parts`.
fn with_parts(bytes: &[u8], parts: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut zip = Writer::new();
    let mut old = Archive::open(bytes).unwrap();
    for name in old.names() {
        if parts.iter().any(|(n, _)| *n == name) {
            continue;
        }
        let data = old.read(&name).unwrap().unwrap();
        zip.deflated(&name, &data);
    }
    for (name, data) in parts {
        zip.deflated(name, data);
    }
    zip.finish()
}

fn styles(inner: &str) -> String {
    format!(r#"<?xml version="1.0" encoding="UTF-8"?><w:styles xmlns:w="{W}">{inner}</w:styles>"#)
}

fn rels(inner: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="{RELS}">{inner}</Relationships>"#
    )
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

fn blocks_text(blocks: &[Block]) -> String {
    let mut out = String::new();
    for b in blocks {
        match b {
            Block::Heading { content, .. } | Block::Paragraph { content, .. } => {
                out.push_str(&plain(content));
                out.push('|');
            }
            Block::List { items, .. } => {
                for item in items {
                    out.push_str(&blocks_text(item));
                }
            }
            Block::Quote(inner) => out.push_str(&blocks_text(inner)),
            Block::Table(t) => {
                for row in &t.rows {
                    for cell in row {
                        out.push_str(&blocks_text(&cell.blocks));
                    }
                }
            }
            Block::Code { text, .. } => {
                out.push_str(text);
                out.push('|');
            }
            _ => {}
        }
    }
    out
}

fn p(s: &str) -> String {
    format!(r#"<w:p><w:r><w:t>{s}</w:t></w:r></w:p>"#)
}

#[test]
fn fixture_docx_structure() {
    let doc = read_docx(&fixture("sample.docx"));
    let heading = doc.blocks.iter().find_map(|b| match b {
        Block::Heading {
            level: 1, content, ..
        } => Some(plain(content)),
        _ => None,
    });
    assert_eq!(heading.as_deref(), Some("Kiln fixture"));
    let list = doc
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::List { ordered, items } => Some((ordered, items)),
            _ => None,
        })
        .expect("a list");
    assert!(list.0.is_none());
    assert_eq!(blocks_text(&list.1[1]), "glaze|");
    let table = doc
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::Table(t) => Some(t),
            _ => None,
        })
        .expect("a table");
    assert_eq!(table.rows.len(), 3);
    assert_eq!(table.head_rows, 1);
    assert!(blocks_text(&table.rows[2][1].blocks).contains("1222"));
    assert!(table.widths.is_empty());
}

/// What the DOCX writer cannot carry: the language of a code block.
fn degrade_for_docx(blocks: &mut [Block]) {
    for block in blocks.iter_mut() {
        match block {
            Block::Code { lang, .. } => *lang = None,
            Block::List { items, .. } => items.iter_mut().for_each(|i| degrade_for_docx(i)),
            Block::Quote(inner) => degrade_for_docx(inner),
            _ => {}
        }
    }
}

#[test]
fn round_trip_docx() {
    let source = everything();
    let bytes = write(&source, "docx").unwrap();
    let back = read_docx(&bytes);
    let mut expected = everything();
    degrade_for_docx(&mut expected.blocks);
    normalise(&mut expected);
    assert_eq!(back.blocks, expected.blocks);
    assert_eq!(back.media, expected.media);
    assert_eq!(back.meta, expected.meta);
    assert_eq!(back.page, expected.page);
    // The same model gives the same bytes.
    assert_eq!(bytes, write(&source, "docx").unwrap());
}

#[test]
fn round_trip_keeps_spans_widths_and_ordered_styles() {
    use kiln_doc::model::{Cell, NumStyle, Ordered, Table};
    let cell = |s: &str, col: u32, row: u32| Cell {
        blocks: vec![para(s)],
        col_span: col,
        row_span: row,
        align: Align::Center,
    };
    let mut doc = Document::default();
    doc.blocks = vec![
        Block::Table(Table {
            look: None,
            caption: Vec::new(),
            head_rows: 0,
            rows: vec![
                vec![cell("tall", 1, 2), cell("a", 1, 1), cell("b", 1, 1)],
                vec![cell("c", 1, 1), cell("d", 1, 1)],
                vec![cell("wide", 2, 1), cell("e", 1, 1)],
            ],
            widths: vec![0.5, 0.25, 0.25],
        }),
        Block::List {
            ordered: Some(Ordered {
                start: 1,
                style: NumStyle::UpperRoman,
            }),
            items: vec![vec![para("one")], vec![para("two")]],
        },
        Block::List {
            ordered: Some(Ordered {
                start: 7,
                style: NumStyle::LowerAlpha,
            }),
            items: vec![vec![para("seven")]],
        },
    ];
    let back = read_docx(&write(&doc, "docx").unwrap());
    let Block::Table(t) = &back.blocks[0] else {
        panic!("{:?}", back.blocks[0])
    };
    assert_eq!(t.rows[0][0].row_span, 2);
    assert_eq!(t.rows[0][0].align, Align::Center);
    assert_eq!(t.rows[1].len(), 2);
    assert_eq!(blocks_text(&t.rows[1][0].blocks), "c|");
    assert_eq!(t.rows[2][0].col_span, 2);
    assert_eq!(t.widths.len(), 3);
    assert!((t.widths[0] - 0.5).abs() < 0.01);
    assert_eq!(back.blocks[1], doc.blocks[1]);
    assert_eq!(back.blocks[2], doc.blocks[2]);
}

#[test]
fn style_numbering_makes_a_list() {
    let body = format!(
        r#"<w:p><w:pPr><w:pStyle w:val="ListBullet"/></w:pPr><w:r><w:t>first</w:t></w:r></w:p><w:p><w:pPr><w:pStyle w:val="ListBullet"/></w:pPr><w:r><w:t>second</w:t></w:r></w:p>{}"#,
        p("after")
    );
    let styles = styles(
        r#"<w:style w:type="paragraph" w:styleId="ListBullet"><w:name w:val="List Bullet"/><w:pPr><w:numPr><w:numId w:val="3"/></w:numPr></w:pPr></w:style>"#,
    );
    let numbering = format!(
        r#"<w:numbering xmlns:w="{W}"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="x"/></w:lvl></w:abstractNum><w:num w:numId="3"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
    );
    let doc = read_docx(&package(
        &body,
        &[
            ("word/styles.xml", &styles),
            ("word/numbering.xml", &numbering),
        ],
    ));
    assert_eq!(doc.blocks.len(), 2, "{:?}", doc.blocks);
    let Block::List { ordered, items } = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks[0])
    };
    assert!(ordered.is_none());
    assert_eq!(items.len(), 2);
    assert_eq!(blocks_text(&items[1]), "second|");
}

#[test]
fn numbering_levels_nest_and_start_values_apply() {
    let item = |num: u32, lvl: u32, s: &str| {
        format!(
            r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="{lvl}"/><w:numId w:val="{num}"/></w:numPr></w:pPr><w:r><w:t>{s}</w:t></w:r></w:p>"#
        )
    };
    let body = [
        item(2, 0, "a"),
        item(2, 1, "a1"),
        item(2, 1, "a2"),
        item(2, 0, "b"),
        item(5, 0, "c"),
    ]
    .concat();
    let numbering = format!(
        r#"<w:numbering xmlns:w="{W}"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="lowerLetter"/></w:lvl><w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum><w:num w:numId="2"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="5"><w:abstractNumId w:val="0"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="4"/></w:lvlOverride></w:num></w:numbering>"#
    );
    let doc = read_docx(&package(&body, &[("word/numbering.xml", &numbering)]));
    assert_eq!(doc.blocks.len(), 2, "{:?}", doc.blocks);
    let Block::List { ordered, items } = &doc.blocks[0] else {
        panic!()
    };
    assert_eq!(ordered.unwrap().start, 1);
    assert_eq!(items.len(), 2);
    let Block::List {
        ordered: inner,
        items: inner_items,
    } = &items[0][1]
    else {
        panic!("{:?}", items[0])
    };
    assert!(inner.is_some());
    assert_eq!(inner_items.len(), 2);
    let Block::List { ordered, .. } = &doc.blocks[1] else {
        panic!()
    };
    assert_eq!(ordered.unwrap().start, 4);
}

#[test]
fn vmerge_becomes_row_span() {
    let cell = |inner: &str, s: &str| {
        format!(r#"<w:tc><w:tcPr>{inner}</w:tcPr><w:p><w:r><w:t>{s}</w:t></w:r></w:p></w:tc>"#)
    };
    let body = format!(
        "<w:tbl><w:tblGrid><w:gridCol w:w=\"1000\"/><w:gridCol w:w=\"1000\"/></w:tblGrid>\
         <w:tr>{}{}</w:tr><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl>",
        cell(r#"<w:vMerge w:val="restart"/>"#, "tall"),
        cell("", "r1"),
        cell("<w:vMerge/>", ""),
        cell("", "r2"),
        cell("", "x"),
        cell("", "r3"),
    );
    let doc = read_docx(&package(&body, &[]));
    let Block::Table(t) = &doc.blocks[0] else {
        panic!()
    };
    assert_eq!(t.rows[0][0].row_span, 2);
    assert_eq!(t.rows[0].len(), 2);
    assert_eq!(blocks_text(&t.rows[1][0].blocks), "r2|");
    assert_eq!(blocks_text(&t.rows[2][0].blocks), "x|");
}

#[test]
fn external_picture_never_fetched() {
    let doc = read_docx(&fixture("hostile/remote-picture.docx"));
    assert!(doc.media.items().is_empty());
    let mut images = 0;
    for b in &doc.blocks {
        if let Block::Paragraph { content, .. } = b {
            images += content
                .iter()
                .filter(|i| matches!(i, Inline::Image { .. }))
                .count();
        }
    }
    assert_eq!(images, 0);
    let all = blocks_text(&doc.blocks);
    assert!(all.contains("Before the picture.") && all.contains("After the picture."));
}

#[test]
fn encrypted_docx_is_protected() {
    let mut bytes = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    bytes.extend_from_slice(&[0u8; 512]);
    assert!(matches!(
        read(&bytes, "docx", None, &no_cancel),
        Err(Error::Protected)
    ));
}

#[test]
fn empty_body_docx_round_trips() {
    let doc = Document::default();
    let bytes = write(&doc, "docx").unwrap();
    let back = read_docx(&bytes);
    assert!(back.blocks.is_empty());
    assert!(back.media.items().is_empty());
    // An empty body in a hand-made file too.
    assert!(read_docx(&package("", &[])).blocks.is_empty());
}

#[test]
fn written_docx_has_outline_levels() {
    let bytes = write(&everything(), "docx").unwrap();
    let mut zip = Archive::open(&bytes).unwrap();
    let styles = String::from_utf8(zip.read("word/styles.xml").unwrap().unwrap()).unwrap();
    let start = styles.find(r#"w:styleId="Heading1""#).unwrap();
    let end = start + styles[start..].find("</w:style>").unwrap();
    assert!(styles[start..end].contains(r#"<w:outlineLvl w:val="0"/>"#));
    for n in 2..=6 {
        assert!(styles.contains(&format!(r#"<w:outlineLvl w:val="{}"/>"#, n - 1)));
    }
    for part in [
        "[Content_Types].xml",
        "_rels/.rels",
        "word/document.xml",
        "word/_rels/document.xml.rels",
        "word/numbering.xml",
        "word/footnotes.xml",
        "docProps/core.xml",
        "word/media/image1.png",
    ] {
        assert!(zip.read(part).unwrap().is_some(), "{part} is missing");
    }
    let footnotes = String::from_utf8(zip.read("word/footnotes.xml").unwrap().unwrap()).unwrap();
    assert!(footnotes.contains(r#"w:id="-1""#) && footnotes.contains(r#"w:id="0""#));
}

fn pandoc() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "pandoc.exe"
    } else {
        "pandoc"
    };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("Pandoc"));
    }
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}

#[test]
fn written_docx_opens_in_pandoc() {
    let Some(pandoc) = pandoc() else {
        eprintln!("skipped: pandoc was not found");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("everything.docx");
    std::fs::write(&file, write(&everything(), "docx").unwrap()).unwrap();
    let mut cmd = std::process::Command::new(pandoc);
    cmd.args(["-f", "docx", "-t", "plain"]).arg(&file);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window.
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("glaze"), "{text}");
    assert!(text.contains("The note text."), "{text}");
}

#[test]
fn headings_styles_and_alignment_come_from_the_style_chain() {
    let styles = styles(
        r#"<w:style w:type="paragraph" w:styleId="Base"><w:name w:val="Base"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
           <w:style w:type="paragraph" w:styleId="Child"><w:name w:val="Child"/><w:basedOn w:val="Base"/><w:pPr><w:jc w:val="center"/></w:pPr><w:rPr><w:b/></w:rPr></w:style>
           <w:style w:type="paragraph" w:styleId="H3"><w:name w:val="heading 3"/></w:style>
           <w:style w:type="paragraph" w:styleId="Loop1"><w:name w:val="Loop1"/><w:basedOn w:val="Loop2"/></w:style>
           <w:style w:type="paragraph" w:styleId="Loop2"><w:name w:val="Loop2"/><w:basedOn w:val="Loop1"/></w:style>
           <w:style w:type="paragraph" w:styleId="TitleX"><w:name w:val="Title"/></w:style>"#,
    );
    let body = r#"<w:p><w:pPr><w:pStyle w:val="Child"/></w:pPr><w:r><w:t>second level</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="H3"/></w:pPr><w:r><w:t>third</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Loop1"/><w:outlineLvl w:val="3"/></w:pPr><w:r><w:t>fourth</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="TitleX"/></w:pPr><w:r><w:t>the title</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Child"/><w:outlineLvl w:val="9"/></w:pPr><w:r><w:t>body text</w:t></w:r></w:p>"#;
    let doc = read_docx(&package(body, &[("word/styles.xml", &styles)]));
    let levels: Vec<Option<u8>> = doc
        .blocks
        .iter()
        .map(|b| match b {
            Block::Heading { level, .. } => Some(*level),
            _ => None,
        })
        .collect();
    assert_eq!(levels, vec![Some(2), Some(3), Some(4), Some(1), None]);
    let Block::Paragraph { content, align } = &doc.blocks[4] else {
        panic!()
    };
    assert_eq!(*align, Align::Center);
    // The style's bold reaches a body paragraph, but not a heading.
    assert_eq!(
        content[0],
        Inline::Text {
            text: "body text".into(),
            style: Style::BOLD
        }
    );
    let Block::Heading { content, .. } = &doc.blocks[0] else {
        panic!()
    };
    assert_eq!(content, &vec![text("second level")]);
}

#[test]
fn a_style_chain_longer_than_32_stops() {
    let mut inner = String::new();
    for n in 0..40 {
        inner.push_str(&format!(
            r#"<w:style w:type="paragraph" w:styleId="S{n}"><w:name w:val="S{n}"/><w:basedOn w:val="S{}"/></w:style>"#,
            n + 1
        ));
    }
    inner.push_str(
        r#"<w:style w:type="paragraph" w:styleId="S40"><w:name w:val="S40"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>"#,
    );
    let body = r#"<w:p><w:pPr><w:pStyle w:val="S0"/></w:pPr><w:r><w:t>deep</w:t></w:r></w:p>"#;
    let doc = read_docx(&package(body, &[("word/styles.xml", &styles(&inner))]));
    assert!(matches!(doc.blocks[0], Block::Paragraph { .. }));
}

#[test]
fn runs_links_fields_notes_and_changes() {
    let body = r#"<w:p>
        <w:r><w:rPr><w:b/><w:i/><w:u w:val="single"/><w:strike/><w:smallCaps/></w:rPr><w:t>all</w:t></w:r>
        <w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:t>up</w:t></w:r>
        <w:r><w:t>a</w:t><w:tab/><w:t>b</w:t><w:br/><w:t>c</w:t></w:r>
        <w:ins w:id="1"><w:r><w:t>inserted</w:t></w:r></w:ins>
        <w:del w:id="2"><w:r><w:delText>deleted</w:delText></w:r></w:del>
        <w:hyperlink r:id="rId9"><w:r><w:t>ext</w:t></w:r></w:hyperlink>
        <w:hyperlink w:anchor="spot"><w:r><w:t>inner</w:t></w:r></w:hyperlink>
        <w:hyperlink r:id="rId8"><w:r><w:t>bad</w:t></w:r></w:hyperlink>
        <w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> HYPERLINK "https://b.example/" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>field</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>
        <w:fldSimple w:instr=" HYPERLINK &quot;https://c.example/&quot; "><w:r><w:t>simple</w:t></w:r></w:fldSimple>
        <w:sdt><w:sdtContent><w:r><w:t>sdt</w:t></w:r></w:sdtContent></w:sdt>
        <w:bookmarkStart w:id="3" w:name="spot"/><w:bookmarkEnd w:id="3"/>
        <w:r><w:footnoteReference w:id="2"/></w:r>
        <w:r><w:endnoteReference w:id="2"/></w:r>
    </w:p>"#;
    let rels = rels(&format!(
        r#"<Relationship Id="rId9" Type="{R}/hyperlink" Target="https://a.example/x" TargetMode="External"/><Relationship Id="rId8" Type="{R}/hyperlink" Target="javascript:alert(1)" TargetMode="External"/>"#
    ));
    let footnotes = format!(
        r#"<w:footnotes xmlns:w="{W}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:id="2"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> the foot</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let endnotes = format!(
        r#"<w:endnotes xmlns:w="{W}"><w:endnote w:id="2"><w:p><w:r><w:t>the end</w:t></w:r></w:p></w:endnote></w:endnotes>"#
    );
    let doc = read_docx(&package(
        body,
        &[
            ("word/_rels/document.xml.rels", &rels),
            ("word/footnotes.xml", &footnotes),
            ("word/endnotes.xml", &endnotes),
        ],
    ));
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks)
    };
    let all = Style::BOLD | Style::ITALIC | Style::UNDERLINE | Style::STRIKE | Style::SMALLCAPS;
    assert_eq!(
        content[0],
        Inline::Text {
            text: "all".into(),
            style: all
        }
    );
    assert_eq!(
        content[1],
        Inline::Text {
            text: "up".into(),
            style: Style::SUP
        }
    );
    assert_eq!(content[2], text("a\tb"));
    assert_eq!(content[3], Inline::Break);
    assert_eq!(content[4], text("cinserted"));
    let links: Vec<(&str, String)> = content
        .iter()
        .filter_map(|i| match i {
            Inline::Link { href, content } => Some((href.as_str(), plain(content))),
            _ => None,
        })
        .collect();
    assert_eq!(
        links,
        vec![
            ("https://a.example/x", "ext".to_string()),
            ("#spot", "inner".to_string()),
            ("https://b.example/", "field".to_string()),
            ("https://c.example/", "simple".to_string()),
        ]
    );
    assert!(!blocks_text(&doc.blocks).contains("deleted"));
    assert!(plain(content).contains("bad") && plain(content).contains("sdt"));
    assert!(content.contains(&Inline::Anchor("spot".into())));
    let notes: Vec<String> = content
        .iter()
        .filter_map(|i| match i {
            Inline::Note(b) => Some(blocks_text(b)),
            _ => None,
        })
        .collect();
    assert_eq!(notes, vec!["the foot|".to_string(), "the end|".to_string()]);
}

#[test]
fn internal_pictures_are_read_with_their_size() {
    let body = r#"<w:p><w:r><w:drawing><wp:inline><wp:extent cx="1270000" cy="635000"/><wp:docPr id="1" name="Picture 1" descr="a red dot"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rId5"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#;
    let rels = rels(&format!(
        r#"<Relationship Id="rId5" Type="{R}/image" Target="media/pic.png"/>"#
    ));
    let base = package(body, &[("word/_rels/document.xml.rels", &rels)]);
    let bytes = with_parts(&base, &[("word/media/pic.png", tiny_png())]);
    let doc = read_docx(&bytes);
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!()
    };
    let Inline::Image {
        alt,
        width_pt,
        height_pt,
        ..
    } = &content[0]
    else {
        panic!("{content:?}")
    };
    assert_eq!(alt, "a red dot");
    assert_eq!(*width_pt, Some(100.0));
    assert_eq!(*height_pt, Some(50.0));
    assert_eq!(doc.media.items().len(), 1);
}

#[test]
fn vml_pictures_horizontal_rules_and_alternate_content() {
    let body = r#"<w:p><w:r><w:pict><v:shape style="width:100pt;height:50pt" alt="vml"><v:imagedata r:id="rId5"/></v:shape></w:pict></w:r></w:p>
        <w:p><w:r><w:pict><v:rect o:hr="t" style="width:0;height:1.5pt"/></w:pict></w:r></w:p>
        <w:p><w:r><mc:AlternateContent><mc:Choice><w:t>chosen</w:t></mc:Choice><mc:Fallback><w:t>fallback</w:t></mc:Fallback></mc:AlternateContent></w:r></w:p>
        <w:p><w:r><w:pict><v:shape alt="remote"><v:imagedata r:id="rId6"/></v:shape></w:pict></w:r></w:p>"#;
    let rels = rels(&format!(
        r#"<Relationship Id="rId5" Type="{R}/image" Target="media/pic.png"/><Relationship Id="rId6" Type="{R}/image" Target="http://127.0.0.1:1/x.png" TargetMode="External"/>"#
    ));
    let base = package(body, &[("word/_rels/document.xml.rels", &rels)]);
    let doc = read_docx(&with_parts(&base, &[("word/media/pic.png", tiny_png())]));
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks)
    };
    let Inline::Image {
        alt,
        width_pt,
        height_pt,
        ..
    } = &content[0]
    else {
        panic!("{content:?}")
    };
    assert_eq!(alt, "vml");
    assert_eq!((*width_pt, *height_pt), (Some(100.0), Some(50.0)));
    assert!(matches!(doc.blocks[1], Block::Rule));
    assert_eq!(blocks_text(&doc.blocks[2..3]), "chosen|");
    assert_eq!(blocks_text(&doc.blocks[3..]), "remote|");
    assert_eq!(doc.media.items().len(), 1);
}

#[test]
fn quotes_code_rules_captions_and_page_breaks() {
    let styles = styles(
        r#"<w:style w:type="paragraph" w:styleId="Quote"><w:name w:val="Quote"/></w:style>
           <w:style w:type="paragraph" w:styleId="SourceCode"><w:name w:val="Source Code"/></w:style>
           <w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/></w:style>"#,
    );
    let body = r#"<w:p><w:pPr><w:pStyle w:val="Quote"/></w:pPr><w:r><w:t>q1</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Quote"/></w:pPr><w:r><w:t>q2</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="SourceCode"/></w:pPr><w:r><w:t>line1</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="SourceCode"/></w:pPr><w:r><w:t>line2</w:t><w:br/><w:t>line3</w:t></w:r></w:p>
        <w:p><w:pPr><w:pBdr><w:bottom w:val="single" w:sz="6"/></w:pBdr></w:pPr></w:p>
        <w:p><w:r><w:t>before</w:t><w:br w:type="page"/><w:t>after</w:t></w:r></w:p>
        <w:p><w:pPr><w:pageBreakBefore/></w:pPr><w:r><w:t>new page</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Caption"/></w:pPr><w:r><w:t>The caption</w:t></w:r></w:p>
        <w:tbl><w:tr><w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
        <w:p><w:pPr><w:pStyle w:val="Caption"/></w:pPr><w:r><w:t>Alone</w:t></w:r></w:p>
        <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1080" w:bottom="1440" w:left="720"/></w:sectPr>"#;
    let doc = read_docx(&package(body, &[("word/styles.xml", &styles)]));
    let kinds: Vec<&str> = doc
        .blocks
        .iter()
        .map(|b| match b {
            Block::Quote(_) => "quote",
            Block::Code { .. } => "code",
            Block::Rule => "rule",
            Block::PageBreak => "break",
            Block::Paragraph { .. } => "p",
            Block::Table(_) => "table",
            _ => "other",
        })
        .collect();
    assert_eq!(
        kinds,
        vec!["quote", "code", "rule", "p", "break", "p", "break", "p", "table", "p"]
    );
    let Block::Quote(q) = &doc.blocks[0] else {
        panic!()
    };
    assert_eq!(q.len(), 2);
    let Block::Code { text, .. } = &doc.blocks[1] else {
        panic!()
    };
    assert_eq!(text, "line1\nline2\nline3");
    let Block::Table(t) = &doc.blocks[8] else {
        panic!()
    };
    assert_eq!(plain(&t.caption), "The caption");
    let page = doc.page.unwrap();
    assert_eq!((page.width_pt, page.height_pt), (612.0, 792.0));
    assert_eq!(page.margins_pt, [72.0, 54.0, 72.0, 36.0]);
}

#[test]
fn a_dtd_is_refused_and_a_missing_body_is_damaged() {
    let mut zip = Writer::new();
    zip.deflated(
        "word/document.xml",
        br#"<?xml version="1.0"?><!DOCTYPE d [<!ENTITY x "y">]><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body/></w:document>"#,
    );
    assert!(matches!(
        read(&zip.finish(), "docx", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    let mut zip = Writer::new();
    zip.deflated("hello.txt", b"hi");
    assert!(matches!(
        read(&zip.finish(), "docx", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    assert!(matches!(
        read(b"not a zip", "docx", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
}

#[test]
fn deep_nesting_keeps_the_text() {
    // Tables inside tables go past the depth cap of 64 and are flattened.
    let mut body = p("the core");
    for _ in 0..70 {
        body = format!("<w:tbl><w:tr><w:tc>{body}</w:tc></w:tr></w:tbl>");
    }
    let doc = read_docx(&package(&body, &[]));
    assert!(blocks_text(&doc.blocks).contains("the core"));
    let mut wrapped = String::from("<w:r><w:t>wrapped</w:t></w:r>");
    for _ in 0..100 {
        wrapped = format!("<w:sdt><w:sdtContent>{wrapped}</w:sdtContent></w:sdt>");
    }
    let doc = read_docx(&package(&format!("<w:p>{wrapped}</w:p>"), &[]));
    assert!(blocks_text(&doc.blocks).contains("wrapped"));
    let mut links = String::from("<w:r><w:t>linked</w:t></w:r>");
    for _ in 0..200 {
        links = format!(r#"<w:hyperlink w:anchor="a">{links}</w:hyperlink>"#);
    }
    let doc = read_docx(&package(&format!("<w:p>{links}</w:p>"), &[]));
    assert!(blocks_text(&doc.blocks).contains("linked"));
}

#[test]
fn a_hostile_deep_document_is_refused_without_a_crash() {
    let depth = 200_000;
    let body = format!(
        "{}{}{}",
        "<w:tbl><w:tr><w:tc>".repeat(depth),
        p("deep"),
        "</w:tc></w:tr></w:tbl>".repeat(depth)
    );
    assert!(matches!(
        read(&package(&body, &[]), "docx", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    let body = format!("{}x{}", "<w:sdt>".repeat(depth), "</w:sdt>".repeat(depth));
    assert!(matches!(
        read(&package(&body, &[]), "docx", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
}

#[test]
#[ignore = "builds a document part of about 66 MB and takes tens of seconds; the caps are tested small in the reader's own tests"]
fn caps_on_blocks_and_cells_stop_the_read_at_full_size() {
    let body = p("x").repeat(MAX_BLOCKS + 1);
    assert!(matches!(
        read(&package(&body, &[]), "docx", None, &no_cancel),
        Err(Error::TooLarge(_))
    ));
    let cells = "<w:tc><w:p/></w:tc>".repeat(MAX_TABLE_CELLS + 1);
    let body = format!("<w:tbl><w:tr>{cells}</w:tr></w:tbl>");
    assert!(matches!(
        read(&package(&body, &[]), "docx", None, &no_cancel),
        Err(Error::TooLarge(_))
    ));
}

#[test]
fn cancel_is_polled_while_the_body_is_read() {
    use std::cell::Cell;
    // `read` polls twice before the body (and once after it), so a poll that
    // says yes only from the fourth call on is answered by the reader's own
    // poll, which comes every 1,024 paragraphs.
    let calls = Cell::new(0usize);
    let cancel = || {
        calls.set(calls.get() + 1);
        calls.get() >= 4
    };
    let bytes = package(&p("x").repeat(5000), &[]);
    assert!(matches!(
        read(&bytes, "docx", None, &cancel),
        Err(Error::Cancelled)
    ));
    assert!(calls.get() >= 4 && calls.get() <= 6, "{}", calls.get());
    // With no cancel the same file reads.
    assert_eq!(read_docx(&bytes).blocks.len(), 5000);
}

#[test]
fn metadata_comes_from_core_properties() {
    let core = r#"<?xml version="1.0"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/"><dc:title>The title</dc:title><dc:creator>A One; B Two</dc:creator><dc:language>fr-FR</dc:language><dcterms:created>2026-01-02T03:04:05Z</dcterms:created></cp:coreProperties>"#;
    let root_rels = rels(&format!(
        r#"<Relationship Id="rId1" Type="{R}/officeDocument" Target="word/document.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>"#
    ));
    let bytes = with_parts(
        &package(&p("hi"), &[]),
        &[
            ("docProps/core.xml", core.as_bytes().to_vec()),
            ("_rels/.rels", root_rels.into_bytes()),
        ],
    );
    let doc = read_docx(&bytes);
    assert_eq!(doc.meta.title.as_deref(), Some("The title"));
    assert_eq!(doc.meta.authors, vec!["A One", "B Two"]);
    assert_eq!(doc.meta.language.as_deref(), Some("fr-FR"));
    assert_eq!(doc.meta.date.as_deref(), Some("2026-01-02T03:04:05Z"));
}

#[test]
fn the_writer_drops_unsafe_links_and_svg_and_keeps_alt_text() {
    let mut doc = Document::default();
    let svg = doc.media.add(
        "image/svg+xml",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#.to_vec(),
        "image1.svg",
    );
    doc.blocks = vec![Block::Paragraph {
        content: vec![
            Inline::Link {
                href: "javascript:alert(1)".into(),
                content: vec![text("bad link")],
            },
            Inline::Image {
                media: svg,
                alt: "vector".into(),
                width_pt: None,
                height_pt: None,
            },
        ],
        align: Align::Left,
    }];
    let bytes = write(&doc, "docx").unwrap();
    let mut zip = Archive::open(&bytes).unwrap();
    let rels =
        String::from_utf8(zip.read("word/_rels/document.xml.rels").unwrap().unwrap()).unwrap();
    assert!(!rels.contains("javascript"));
    let back = read_docx(&bytes);
    assert_eq!(blocks_text(&back.blocks), "bad linkvector|");
}

#[test]
fn an_unsized_picture_is_sized_from_its_pixels_within_the_text_width() {
    let mut doc = Document::default();
    let big = image::RgbaImage::from_pixel(2000, 1000, image::Rgba([1, 2, 3, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    big.write_to(&mut out, image::ImageFormat::Png).unwrap();
    let id = doc.media.add("image/png", out.into_inner(), "image1.png");
    let small = doc.media.add("image/png", tiny_png(), "image2.png");
    doc.page = Some(kiln_doc::PageSetup {
        width_pt: 612.0,
        height_pt: 792.0,
        margins_pt: [72.0; 4],
    });
    let image = |media| Inline::Image {
        media,
        alt: String::new(),
        width_pt: None,
        height_pt: None,
    };
    doc.blocks = vec![Block::Paragraph {
        content: vec![image(id), image(small)],
        align: Align::Left,
    }];
    let back = read_docx(&write(&doc, "docx").unwrap());
    let Block::Paragraph { content, .. } = &back.blocks[0] else {
        panic!()
    };
    let size = |i: &Inline| match i {
        Inline::Image {
            width_pt,
            height_pt,
            ..
        } => (width_pt.unwrap(), height_pt.unwrap()),
        other => panic!("{other:?}"),
    };
    assert_eq!(size(&content[0]), (468.0, 234.0));
    assert_eq!(size(&content[1]), (1.5, 1.5));
}

#[test]
fn paper_follows_the_locale_with_72_point_margins() {
    let page = paper_for_locale();
    assert_eq!(page.margins_pt, [72.0; 4]);
    let a4 = (page.width_pt - 595.3).abs() < 0.5 && (page.height_pt - 841.9).abs() < 0.5;
    let letter = page.width_pt == 612.0 && page.height_pt == 792.0;
    assert!(a4 || letter, "{page:?}");
}

fn table_of(rows: usize, cols: usize) -> Document {
    use kiln_doc::model::Table;
    let mut doc = Document::default();
    doc.blocks = vec![
        para("before"),
        Block::Table(Table {
            look: None,
            caption: Vec::new(),
            head_rows: 0,
            rows: (0..rows)
                .map(|_| (0..cols).map(|_| kiln_doc::Cell::default()).collect())
                .collect(),
            widths: Vec::new(),
        }),
    ];
    doc
}

fn document_xml(doc: &Document) -> String {
    let bytes = write(doc, "docx").unwrap();
    let mut zip = Archive::open(&bytes).unwrap();
    String::from_utf8(zip.read("word/document.xml").unwrap().unwrap()).unwrap()
}

#[test]
fn tables_with_every_cell_empty_keep_a_cell_in_every_row() {
    for (rows, cols) in [(1, 1), (3, 3), (2, 5)] {
        let xml = document_xml(&table_of(rows, cols));
        assert!(!xml.contains("<w:tr></w:tr>"), "{rows}x{cols}");
        assert_eq!(xml.matches("<w:tr>").count(), rows);
        assert_eq!(xml.matches("<w:tc>").count(), rows * cols, "{rows}x{cols}");
        assert_eq!(xml.matches("<w:gridCol ").count(), cols);
        // Every row holds a cell, and every cell ends with a paragraph.
        for row in xml.split("<w:tr>").skip(1) {
            let row = &row[..row.find("</w:tr>").unwrap()];
            assert!(row.contains("<w:tc>"));
        }
        assert_eq!(xml.matches("<w:p/></w:tc>").count(), rows * cols);
    }
}

#[test]
fn a_table_with_no_rows_is_not_written() {
    let xml = document_xml(&table_of(0, 0));
    assert!(!xml.contains("<w:tbl>"));
    let back = read_docx(&write(&table_of(0, 0), "docx").unwrap());
    assert_eq!(blocks_text(&back.blocks), "before|");
}

fn soffice() -> Option<PathBuf> {
    let path = PathBuf::from(r"C:\Program Files\LibreOffice\program\soffice.com");
    path.is_file().then_some(path)
}

/// Converts `docx` to a PDF with LibreOffice, headless, and returns the PDF.
fn libreoffice_pdf(soffice: &PathBuf, dir: &std::path::Path, name: &str, docx: &[u8]) -> Vec<u8> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let input = dir.join(format!("{name}.docx"));
    std::fs::write(&input, docx).unwrap();
    let out_dir = dir.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let profile = dir.join("profile").to_string_lossy().replace('\\', "/");
    let mut cmd = Command::new(soffice);
    cmd.args(["--headless", "--norestore", "--nologo"])
        .arg(format!("-env:UserInstallation=file:///{profile}"))
        .args(["--convert-to", "pdf", "--outdir"])
        .arg(&out_dir)
        .arg(&input)
        .env("SAL_DISABLE_DEFAULTPRINTER", "1")
        .env("SAL_DISABLE_PRINTERLIST", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window.
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > Duration::from_secs(180) {
            let _ = child.kill();
            panic!("LibreOffice did not finish converting {name}");
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    assert!(status.success(), "LibreOffice failed on {name}: {status}");
    std::fs::read(out_dir.join(format!("{name}.pdf"))).unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[test]
fn written_docx_converts_to_pdf_in_libreoffice() {
    let Some(soffice) = soffice() else {
        eprintln!("skipped: LibreOffice was not found");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    for (name, doc) in [
        ("everything", everything()),
        ("empty-table", table_of(3, 3)),
        ("no-row-table", table_of(0, 0)),
    ] {
        let pdf = libreoffice_pdf(&soffice, dir.path(), name, &write(&doc, "docx").unwrap());
        assert!(pdf.starts_with(b"%PDF"), "{name}");
    }
}

#[test]
fn a_note_referred_to_many_times_is_read_once() {
    let body = format!(
        "<w:p>{}</w:p>",
        r#"<w:r><w:footnoteReference w:id="2"/></w:r>"#.repeat(10_000)
    );
    let footnotes = format!(
        r#"<w:footnotes xmlns:w="{W}"><w:footnote w:id="2"><w:p><w:r><w:t>{}</w:t></w:r></w:p></w:footnote></w:footnotes>"#,
        "n".repeat(10_000)
    );
    let doc = read_docx(&package(&body, &[("word/footnotes.xml", &footnotes)]));
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks)
    };
    let notes = content
        .iter()
        .filter(|i| matches!(i, Inline::Note(_)))
        .count();
    assert_eq!(notes, 1);
    assert!(content.contains(&text(&"[2]".repeat(9_999))));
}

#[test]
fn a_numbered_list_goes_on_after_a_paragraph_interrupts_it() {
    let item = |s: &str| {
        format!(
            r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>{s}</w:t></w:r></w:p>"#
        )
    };
    let body = [item("one"), item("two"), p("between"), item("three")].concat();
    let numbering = format!(
        r#"<w:numbering xmlns:w="{W}"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum><w:num w:numId="2"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
    );
    let doc = read_docx(&package(&body, &[("word/numbering.xml", &numbering)]));
    assert_eq!(doc.blocks.len(), 3, "{:?}", doc.blocks);
    let Block::List { ordered, .. } = &doc.blocks[2] else {
        panic!("{:?}", doc.blocks[2])
    };
    assert_eq!(ordered.unwrap().start, 3);
}

#[test]
fn a_footnote_that_ends_in_a_table_ends_in_a_paragraph() {
    use kiln_doc::model::{Cell, Table};
    let mut doc = Document::default();
    doc.blocks = vec![Block::Paragraph {
        content: vec![
            text("see"),
            Inline::Note(vec![Block::Table(Table {
                rows: vec![vec![Cell {
                    blocks: vec![para("cell")],
                    ..Cell::default()
                }]],
                ..Table::default()
            })]),
        ],
        align: Align::Left,
    }];
    let bytes = write(&doc, "docx").unwrap();
    let mut zip = Archive::open(&bytes).unwrap();
    let notes = String::from_utf8(zip.read("word/footnotes.xml").unwrap().unwrap()).unwrap();
    let last = notes.rfind("<w:footnote ").unwrap();
    assert!(
        notes[last..].contains("</w:tbl><w:p/></w:footnote>"),
        "{notes}"
    );
}

#[test]
fn a_document_in_another_namespace_is_unsupported() {
    let mut zip = Writer::new();
    zip.deflated(
        "word/document.xml",
        br#"<?xml version="1.0"?><w:document xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main"><w:body><w:p><w:r><w:t>x</w:t></w:r></w:p></w:body></w:document>"#,
    );
    assert!(matches!(
        read(&zip.finish(), "docx", None, &no_cancel),
        Err(Error::Unsupported(_))
    ));
}
