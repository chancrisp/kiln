//! The ODT reader.

use super::*;
use crate::common::{everything, para, text, tiny_png};
use kiln_doc::model::{NumStyle, Ordered, Style};
use kiln_doc::write::write;
use kiln_doc::Error;

#[test]
fn fixture_odt_structure() {
    let doc = read_odt(&fixture("sample.odt"));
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
    // The page, the title and the emphasis come from the file too.
    let page = doc.page.expect("a page");
    assert_eq!((page.width_pt, page.height_pt), (612.0, 792.0));
    assert_eq!(page.margins_pt, [72.0; 4]);
    assert_eq!(doc.meta.title.as_deref(), Some("Kiln fixture"));
    let intro = doc
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::Paragraph { content, .. } if plain(content).starts_with("A small") => {
                Some(content)
            }
            _ => None,
        })
        .unwrap();
    assert!(intro.iter().any(|i| matches!(
        i,
        Inline::Text { text, style } if text == "emphasis" && *style == Style::ITALIC
    )));
    assert!(intro.iter().any(|i| matches!(
        i,
        Inline::Text { text, style } if text == "strong text" && *style == Style::BOLD
    )));
}

#[test]
fn bold_from_parent_style() {
    let auto = r#"
        <style:style style:name="Strong" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style>
        <style:style style:name="T1" style:family="text" style:parent-style-name="Strong"/>
        <style:style style:name="BoldPara" style:family="paragraph"><style:text-properties fo:font-weight="700"/></style:style>
        <style:style style:name="P1" style:family="paragraph" style:parent-style-name="BoldPara"/>
    "#;
    let body = format!(
        "{}{}",
        r#"<text:p>plain <text:span text:style-name="T1">bold</text:span></text:p>"#,
        r#"<text:p text:style-name="P1">whole</text:p>"#
    );
    let doc = read_odt(&odt(auto, &body));
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!()
    };
    assert_eq!(
        content,
        &vec![
            text("plain "),
            Inline::Text {
                text: "bold".to_string(),
                style: Style::BOLD
            }
        ]
    );
    let Block::Paragraph { content, .. } = &doc.blocks[1] else {
        panic!()
    };
    assert_eq!(
        content,
        &vec![Inline::Text {
            text: "whole".to_string(),
            style: Style::BOLD
        }]
    );
}

#[test]
fn every_mark_comes_from_a_style_property() {
    let auto = r#"
        <style:style style:name="U" style:family="text"><style:text-properties style:text-underline-style="solid"/></style:style>
        <style:style style:name="S" style:family="text"><style:text-properties style:text-line-through-style="solid"/></style:style>
        <style:style style:name="Sup" style:family="text"><style:text-properties style:text-position="super 58%"/></style:style>
        <style:style style:name="Sub" style:family="text"><style:text-properties style:text-position="-33% 58%"/></style:style>
        <style:style style:name="Caps" style:family="text"><style:text-properties fo:font-variant="small-caps"/></style:style>
        <style:style style:name="Mono" style:family="text"><style:text-properties fo:font-family="'Courier New'"/></style:style>
        <style:style style:name="Off" style:family="text"><style:text-properties fo:font-weight="normal" style:text-underline-style="none"/></style:style>
        <style:style style:name="B" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style>
    "#;
    let spans = [
        ("U", Style::UNDERLINE),
        ("S", Style::STRIKE),
        ("Sup", Style::SUP),
        ("Sub", Style::SUB),
        ("Caps", Style::SMALLCAPS),
        ("Mono", Style::CODE),
        ("Source_20_Text", Style::CODE),
        ("Strong_20_Emphasis", Style::BOLD),
    ];
    let body: String = spans
        .iter()
        .map(|(s, _)| format!(r#"<text:span text:style-name="{s}">{s}</text:span> "#))
        .collect();
    let body = format!(
        "{}{}",
        p(&body),
        r#"<text:p><text:span text:style-name="B">on <text:span text:style-name="Off">off</text:span></text:span></text:p>"#
    );
    let doc = read_odt(&odt(auto, &body));
    let Block::Paragraph { content, .. } = &doc.blocks[0] else {
        panic!()
    };
    for (name, style) in spans {
        assert!(
            content.iter().any(|i| matches!(
                i,
                Inline::Text { text, style: s } if text == name && *s == style
            )),
            "{name}: {content:?}"
        );
    }
    let Block::Paragraph { content, .. } = &doc.blocks[1] else {
        panic!()
    };
    assert_eq!(
        content,
        &vec![
            Inline::Text {
                text: "on ".to_string(),
                style: Style::BOLD
            },
            text("off")
        ]
    );
}

#[test]
fn a_style_chain_longer_than_32_stops() {
    let chain = |depth: usize| {
        let mut auto = String::from(
            r#"<style:style style:name="S0" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style>"#,
        );
        for i in 1..=depth {
            auto.push_str(&format!(
                r#"<style:style style:name="S{i}" style:family="text" style:parent-style-name="S{}"/>"#,
                i - 1
            ));
        }
        let body = p(&format!(
            r#"<text:span text:style-name="S{depth}">x</text:span>"#
        ));
        read_odt(&odt(&auto, &body))
    };
    assert_eq!(
        first_inlines(&chain(30)),
        &[Inline::Text {
            text: "x".to_string(),
            style: Style::BOLD
        }]
    );
    assert_eq!(first_inlines(&chain(40)), &[text("x")]);
    // A style that is its own ancestor ends too.
    let auto = r#"<style:style style:name="A" style:family="text" style:parent-style-name="B"/><style:style style:name="B" style:family="text" style:parent-style-name="A"/>"#;
    let doc = read_odt(&odt(
        auto,
        &p(r#"<text:span text:style-name="A">x</text:span>"#),
    ));
    assert_eq!(first_inlines(&doc), &[text("x")]);
}

#[test]
fn covered_cells_become_spans() {
    let body = r#"<table:table table:name="T">
        <table:table-column table:number-columns-repeated="3"/>
        <table:table-row>
          <table:table-cell table:number-columns-spanned="2" table:number-rows-spanned="2"><text:p>wide</text:p></table:table-cell>
          <table:covered-table-cell/>
          <table:table-cell><text:p>c</text:p></table:table-cell>
        </table:table-row>
        <table:table-row>
          <table:covered-table-cell/><table:covered-table-cell/>
          <table:table-cell><text:p>f</text:p></table:table-cell>
        </table:table-row>
    </table:table>"#;
    let doc = read_odt(&odt("", body));
    let Block::Table(t) = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks)
    };
    assert_eq!(t.rows[0].len(), 2);
    assert_eq!((t.rows[0][0].col_span, t.rows[0][0].row_span), (2, 2));
    assert_eq!(blocks_text(&t.rows[0][0].blocks), "wide|");
    assert_eq!(blocks_text(&t.rows[0][1].blocks), "c|");
    // The covered cells are not cells of their own.
    assert_eq!(blocks_text(&t.rows[1][0].blocks), "f|");
    assert_eq!((t.rows[1][0].col_span, t.rows[1][0].row_span), (1, 1));
}

#[test]
fn repeated_rows_header_rows_and_column_widths() {
    let auto = r#"
        <style:style style:name="C1" style:family="table-column"><style:table-column-properties style:column-width="1in"/></style:style>
        <style:style style:name="C2" style:family="table-column"><style:table-column-properties style:column-width="3in"/></style:style>"#;
    let body = r#"<table:table table:name="T">
        <table:table-column table:style-name="C1"/><table:table-column table:style-name="C2"/>
        <table:table-header-rows><table:table-row>
          <table:table-cell><text:p>h1</text:p></table:table-cell><table:table-cell><text:p>h2</text:p></table:table-cell>
        </table:table-row></table:table-header-rows>
        <table:table-row-group><table:table-row table:number-rows-repeated="3">
          <table:table-cell table:number-columns-repeated="2"><text:p>r</text:p></table:table-cell>
        </table:table-row></table:table-row-group>
    </table:table>"#;
    let doc = read_odt(&odt(auto, body));
    let Block::Table(t) = &doc.blocks[0] else {
        panic!()
    };
    assert_eq!(t.head_rows, 1);
    assert_eq!(t.rows.len(), 4);
    assert!(t.rows[1..].iter().all(|r| r.len() == 2));
    assert_eq!(t.widths, vec![0.25, 0.75]);
}

#[test]
fn huge_repeat_counts_are_refused_not_expanded() {
    let rows = r#"<table:table table:name="T"><table:table-row table:number-rows-repeated="1000000000"><table:table-cell><text:p/></table:table-cell></table:table-row></table:table>"#;
    assert!(matches!(
        read(&odt("", rows), "odt", None, &no_cancel),
        Err(Error::TooLarge(_))
    ));
    let cells = r#"<table:table table:name="T"><table:table-row><table:table-cell table:number-columns-repeated="1000000000"><text:p>x</text:p></table:table-cell></table:table-row></table:table>"#;
    assert!(matches!(
        read(&odt("", cells), "odt", None, &no_cancel),
        Err(Error::TooLarge(_))
    ));
    let empty = r#"<table:table table:name="T"><table:table-row table:number-rows-repeated="1000000000"/></table:table>"#;
    assert!(matches!(
        read(&odt("", empty), "odt", None, &no_cancel),
        Err(Error::TooLarge(_))
    ));
    // A column count that is huge costs nothing: the widths are dropped.
    let cols = r#"<table:table table:name="T"><table:table-column table:number-columns-repeated="1000000000"/><table:table-row><table:table-cell><text:p>x</text:p></table:table-cell></table:table-row></table:table>"#;
    let doc = read_odt(&odt("", cols));
    let Block::Table(t) = &doc.blocks[0] else {
        panic!()
    };
    assert!(t.widths.is_empty());
}

#[test]
fn external_image_href_never_read() {
    let png = tiny_png();
    let frame = |href: &str, alt: &str| {
        format!(
            r#"<draw:frame svg:width="1in" svg:height="1in"><draw:image xlink:href="{href}"/><svg:desc>{alt}</svg:desc></draw:frame>"#
        )
    };
    let hrefs = [
        "http://example.com/Pictures/a.png",
        "https://example.com/a.png",
        "file:///C:/Pictures/a.png",
        "C:/Pictures/a.png",
        "C:\\Pictures\\a.png",
        "../Pictures/a.png",
        "Pictures/../Pictures/a.png",
        "/Pictures/a.png",
        "\\\\server\\share\\a.png",
        "//server/share/a.png",
        "ftp://example.com/a.png",
        "",
    ];
    let mut body = String::new();
    for (i, href) in hrefs.iter().enumerate() {
        body.push_str(&p(&frame(href, &format!("outside{i}"))));
    }
    body.push_str(&p(&frame("Pictures/a.png", "inside")));
    body.push_str(&p(&frame("./Pictures/a.png", "inside again")));
    let bytes = package(&content("", &body), &[("Pictures/a.png", &png)]);
    let doc = read_odt(&bytes);
    // Only the two that name the picture inside the package are read, and
    // they are the same picture.
    assert_eq!(doc.media.items().len(), 1);
    let mut images = 0;
    for (i, b) in doc.blocks.iter().enumerate() {
        let Block::Paragraph { content, .. } = b else {
            panic!()
        };
        let has_image = content.iter().any(|c| matches!(c, Inline::Image { .. }));
        if i < hrefs.len() {
            assert!(!has_image, "{}", hrefs[i]);
            assert_eq!(plain(content), format!("outside{i}"));
        }
        images += usize::from(has_image);
    }
    assert_eq!(images, 2);
    // A link to a file or a script keeps its text and loses its target.
    let link = |href: &str| format!(r#"<text:a xlink:href="{href}">go</text:a>"#);
    let body = [
        "file:///C:/secret.txt",
        "javascript:alert(1)",
        "other.odt",
        "https://ok.example/",
        "mailto:a@b.example",
        "#here",
    ]
    .iter()
    .map(|h| p(&link(h)))
    .collect::<String>();
    let doc = read_odt(&odt("", &body));
    let hrefs: Vec<Option<&str>> = doc
        .blocks
        .iter()
        .map(|b| match b {
            Block::Paragraph { content, .. } => match &content[0] {
                Inline::Link { href, .. } => Some(href.as_str()),
                _ => None,
            },
            _ => panic!(),
        })
        .collect();
    assert_eq!(
        hrefs,
        vec![
            None,
            None,
            None,
            Some("https://ok.example/"),
            Some("mailto:a@b.example"),
            Some("#here")
        ]
    );
    assert_eq!(blocks_text(&doc.blocks), "go|".repeat(6));
}

#[test]
fn internal_pictures_are_read_with_their_size_and_alt_text() {
    let png = tiny_png();
    let b64 = kiln_doc::media::base64_encode(&png);
    let body = p(&[
        r#"<draw:frame svg:width="2in" svg:height="36pt"><draw:image xlink:href="Pictures/a%2Epng"/><svg:title>the title</svg:title><svg:desc>the alt</svg:desc></draw:frame>"#.to_string(),
        format!(
            r#"<draw:frame svg:width="10pt"><draw:image><office:binary-data>{b64}</office:binary-data></draw:image></draw:frame>"#
        ),
        r#"<draw:frame><draw:image xlink:href="Pictures/not-an-image.png"/><svg:desc>broken</svg:desc></draw:frame>"#.to_string(),
        r#"<draw:frame><draw:image xlink:href="Pictures/missing.png"/><svg:desc>missing</svg:desc></draw:frame>"#.to_string(),
    ]
    .concat());
    let bytes = package(
        &content("", &body),
        &[
            ("Pictures/a.png", &png),
            ("Pictures/not-an-image.png", b"hello"),
        ],
    );
    let doc = read_odt(&bytes);
    assert_eq!(doc.media.items().len(), 1);
    let content = first_inlines(&doc);
    assert_eq!(
        content[0],
        Inline::Image {
            media: kiln_doc::MediaId(0),
            alt: "the alt".to_string(),
            width_pt: Some(144.0),
            height_pt: Some(36.0),
        }
    );
    assert!(matches!(
        &content[1],
        Inline::Image { width_pt: Some(w), height_pt: None, alt, .. } if *w == 10.0 && alt.is_empty()
    ));
    assert_eq!(plain(&content[2..]), "brokenmissing");
}

#[test]
fn encrypted_odt_is_protected() {
    let manifest = r#"<?xml version="1.0" encoding="UTF-8"?>
        <manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.3">
          <manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/>
          <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml" manifest:size="1000">
            <manifest:encryption-data manifest:checksum-type="SHA1/1K" manifest:checksum="AAAA">
              <manifest:algorithm manifest:algorithm-name="http://www.w3.org/2001/04/xmlenc#aes256-cbc" manifest:initialisation-vector="AAAA"/>
              <manifest:key-derivation manifest:key-derivation-name="PBKDF2" manifest:salt="AAAA" manifest:iteration-count="100000"/>
            </manifest:encryption-data>
          </manifest:file-entry>
        </manifest:manifest>"#;
    // The content part of an encrypted file is not XML.
    let mut zip = Writer::new();
    zip.stored("mimetype", b"application/vnd.oasis.opendocument.text");
    zip.deflated("META-INF/manifest.xml", manifest.as_bytes());
    zip.deflated("content.xml", &[0x8f, 0x13, 0x77, 0xa0, 0x02, 0xff]);
    assert!(matches!(
        read(&zip.finish(), "odt", None, &no_cancel),
        Err(Error::Protected)
    ));
    // A plain manifest is fine.
    let bytes = write(&everything(), "odt").unwrap();
    assert!(read(&bytes, "odt", None, &no_cancel).is_ok());
}

#[test]
fn damaged_and_foreign_packages_are_refused() {
    // A type declaration is refused.
    let with_dtd = content("", &p("x")).replace(
        "<office:document-content",
        "<!DOCTYPE d [<!ENTITY e SYSTEM \"file:///c:/x\">]><office:document-content",
    );
    assert!(matches!(
        read(&package(&with_dtd, &[]), "odt", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    // No content part.
    let mut zip = Writer::new();
    zip.stored("mimetype", b"application/vnd.oasis.opendocument.text");
    assert!(matches!(
        read(&zip.finish(), "odt", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    // Not a zip file.
    assert!(matches!(
        read(b"not a zip", "odt", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    // A spreadsheet is not a text document.
    let mut zip = Writer::new();
    zip.stored(
        "mimetype",
        b"application/vnd.oasis.opendocument.spreadsheet",
    );
    zip.deflated("content.xml", content("", "").as_bytes());
    assert!(matches!(
        read(&zip.finish(), "odt", None, &no_cancel),
        Err(Error::Unsupported(_))
    ));
    let sheet = content("", "").replace("<office:text>", "<office:spreadsheet>");
    let sheet = sheet.replace("</office:text>", "</office:spreadsheet>");
    assert!(matches!(
        read(&package(&sheet, &[]), "odt", None, &no_cancel),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn white_space_follows_the_rules_of_the_format() {
    let body = p("  a   b<text:s text:c=\"3\"/>c<text:tab/>d<text:line-break/>e\n   f <text:span> g</text:span>");
    let doc = read_odt(&odt("", &body));
    assert_eq!(
        first_inlines(&doc),
        &[text("a b   c\td"), Inline::Break, text("e f g"),]
    );
    // A huge space count is capped, not allocated.
    let body = p("a<text:s text:c=\"1000000000\"/>b");
    let doc = read_odt(&odt("", &body));
    assert!(plain(first_inlines(&doc)).len() < 1000);
}

#[test]
fn headings_bookmarks_and_titles() {
    let auto = r#"
        <style:style style:name="H2" style:family="paragraph" style:default-outline-level="2"/>
        <style:style style:name="P7" style:family="paragraph" style:parent-style-name="H2"/>"#;
    let body = concat!(
        r#"<text:p text:style-name="Title">The title</text:p>"#,
        r#"<text:h text:outline-level="9">deep</text:h>"#,
        r#"<text:h>no level</text:h>"#,
        r#"<text:h text:outline-level="2"><text:bookmark-start text:name="mark"/>marked<text:bookmark-end text:name="mark"/></text:h>"#,
        r#"<text:p text:style-name="P7">by style</text:p>"#,
        r#"<text:p text:style-name="Heading_20_3">by name</text:p>"#,
        r#"<text:p><text:bookmark text:name="spot"/>text</text:p>"#,
        r#"<text:p text:style-name="Heading_20_1"/>"#,
    );
    let doc = read_odt(&odt(auto, body));
    let heads: Vec<(u8, String, Option<String>)> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Heading { level, content, id } => Some((*level, plain(content), id.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        heads,
        vec![
            (1, "The title".to_string(), None),
            (6, "deep".to_string(), None),
            (1, "no level".to_string(), None),
            (2, "marked".to_string(), Some("mark".to_string())),
            (2, "by style".to_string(), None),
            (3, "by name".to_string(), None),
        ]
    );
    assert_eq!(doc.meta.title.as_deref(), Some("The title"));
    let Block::Paragraph { content, .. } = doc.blocks.last().unwrap() else {
        panic!()
    };
    assert_eq!(content[0], Inline::Anchor("spot".to_string()));
}

#[test]
fn lists_take_their_numbering_from_the_list_style() {
    let auto = r#"
        <text:list-style style:name="Num">
          <text:list-level-style-number text:level="1" style:num-format="a" text:start-value="4"/>
          <text:list-level-style-bullet text:level="2" text:bullet-char="o"/>
          <text:list-level-style-number text:level="3" style:num-format="I"/>
        </text:list-style>"#;
    let body = r#"<text:list text:style-name="Num">
        <text:list-item><text:p>first</text:p>
          <text:list><text:list-item><text:p>inner</text:p>
            <text:list><text:list-item><text:p>innermost</text:p></text:list-item></text:list>
          </text:list-item></text:list>
        </text:list-item>
        <text:list-item><text:p>second</text:p></text:list-item>
      </text:list>
      <text:list text:style-name="Num"><text:list-item text:start-value="9"><text:p>nine</text:p></text:list-item></text:list>
      <text:list><text:list-item><text:p>no style</text:p></text:list-item></text:list>"#;
    let doc = read_odt(&odt(auto, body));
    let Block::List { ordered, items } = &doc.blocks[0] else {
        panic!()
    };
    assert_eq!(
        *ordered,
        Some(Ordered {
            start: 4,
            style: NumStyle::LowerAlpha
        })
    );
    assert_eq!(items.len(), 2);
    let Block::List { ordered, items } = &items[0][1] else {
        panic!("{:?}", items[0])
    };
    assert!(ordered.is_none());
    let Block::List { ordered, .. } = &items[0][1] else {
        panic!()
    };
    assert_eq!(
        *ordered,
        Some(Ordered {
            start: 1,
            style: NumStyle::UpperRoman
        })
    );
    let Block::List { ordered, .. } = &doc.blocks[1] else {
        panic!()
    };
    assert_eq!(ordered.unwrap().start, 9);
    let Block::List { ordered, .. } = &doc.blocks[2] else {
        panic!()
    };
    assert!(ordered.is_none());
}

#[test]
fn notes_sections_changes_and_quotes() {
    let auto = r#"
        <style:style style:name="Br" style:family="paragraph"><style:paragraph-properties fo:break-before="page"/></style:style>
        <style:style style:name="Ba" style:family="paragraph"><style:paragraph-properties fo:break-after="page"/></style:style>
        <style:style style:name="Rl" style:family="paragraph"><style:paragraph-properties fo:border-bottom="0.5pt solid #000000"/></style:style>"#;
    let body = concat!(
        r#"<text:tracked-changes><text:changed-region><text:deletion><text:p>deleted text</text:p></text:deletion></text:changed-region></text:tracked-changes>"#,
        r#"<text:p>kept<text:change-start text:change-id="c"/> inserted<text:change-end text:change-id="c"/></text:p>"#,
        r#"<text:p>word<text:note text:note-class="footnote"><text:note-citation>1</text:note-citation><text:note-body><text:p>the note<text:note><text:note-body><text:p>nested</text:p></text:note-body></text:note></text:p></text:note-body></text:note>.</text:p>"#,
        r#"<text:section><text:p>in a section</text:p></text:section>"#,
        r#"<text:table-of-content><text:index-body><text:index-title><text:p>Contents</text:p></text:index-title><text:p>an entry</text:p></text:index-body></text:table-of-content>"#,
        r#"<text:p text:style-name="Quotations">one</text:p><text:p text:style-name="Quotations">two</text:p>"#,
        r#"<text:p text:style-name="Preformatted_20_Text">code<text:s text:c="2"/>1</text:p><text:p text:style-name="Preformatted_20_Text"/><text:p text:style-name="Preformatted_20_Text">code 2</text:p>"#,
        r#"<text:p text:style-name="Caption">A caption</text:p><table:table table:name="T"><table:table-row><table:table-cell><text:p>c</text:p></table:table-cell></table:table-row></table:table>"#,
        r#"<text:p text:style-name="Br">after a break</text:p>"#,
        r#"<text:p text:style-name="Ba">before a break</text:p>"#,
        r#"<text:p text:style-name="Horizontal_20_Line"/><text:p text:style-name="Rl"/>"#,
        r#"<text:soft-page-break/><text:p>end</text:p>"#,
    );
    let doc = read_odt(&odt(auto, body));
    let text_of = blocks_text(&doc.blocks);
    assert!(!text_of.contains("deleted"));
    assert!(!text_of.contains("Contents"));
    assert_eq!(doc.blocks[0], para("kept inserted"));
    let Block::Paragraph { content, .. } = &doc.blocks[1] else {
        panic!()
    };
    assert_eq!(content[0], text("word"));
    assert_eq!(content[1], Inline::Note(vec![para("the note")]));
    assert_eq!(content[2], text("."));
    assert_eq!(doc.blocks[2], para("in a section"));
    assert_eq!(doc.blocks[3], para("an entry"));
    assert_eq!(doc.blocks[4], Block::Quote(vec![para("one"), para("two")]));
    assert_eq!(
        doc.blocks[5],
        Block::Code {
            text: "code  1\n\ncode 2".to_string(),
            lang: None
        }
    );
    let Block::Table(t) = &doc.blocks[6] else {
        panic!("{:?}", doc.blocks[6])
    };
    assert_eq!(plain(&t.caption), "A caption");
    assert_eq!(doc.blocks[7], Block::PageBreak);
    assert_eq!(doc.blocks[8], para("after a break"));
    assert_eq!(doc.blocks[9], para("before a break"));
    assert_eq!(doc.blocks[10], Block::PageBreak);
    assert_eq!(doc.blocks[11], Block::Rule);
    assert_eq!(doc.blocks[12], Block::Rule);
    assert_eq!(doc.blocks[13], para("end"));
    assert_eq!(doc.blocks.len(), 14);
}

#[test]
fn page_layout_and_metadata_come_from_the_styles_and_meta_parts() {
    let styles = format!(
        r#"<office:document-styles {NS}><office:automatic-styles>
          <style:page-layout style:name="pm1"><style:page-layout-properties fo:page-width="21cm" fo:page-height="29.7cm" fo:margin="1in" fo:margin-left="0.5in"/></style:page-layout>
        </office:automatic-styles><office:master-styles><style:master-page style:name="Standard" style:page-layout-name="pm1"/></office:master-styles></office:document-styles>"#
    );
    let meta = format!(
        r#"<office:document-meta {NS}><office:meta><dc:title>A title</dc:title><meta:initial-creator>Ada; Grace </meta:initial-creator><dc:language>fr-FR</dc:language><dc:date>2026-01-02T03:04:05</dc:date></office:meta></office:document-meta>"#
    );
    let bytes = package(
        &content("", &p("x")),
        &[
            ("styles.xml", styles.as_bytes()),
            ("meta.xml", meta.as_bytes()),
        ],
    );
    let doc = read_odt(&bytes);
    let page = doc.page.unwrap();
    assert!((page.width_pt - 595.28).abs() < 0.01 && (page.height_pt - 841.89).abs() < 0.01);
    assert_eq!(page.margins_pt, [72.0, 72.0, 72.0, 36.0]);
    assert_eq!(doc.meta.title.as_deref(), Some("A title"));
    assert_eq!(doc.meta.authors, vec!["Ada", "Grace"]);
    assert_eq!(doc.meta.language.as_deref(), Some("fr-FR"));
    assert_eq!(doc.meta.date.as_deref(), Some("2026-01-02T03:04:05"));
    // A file with no page layout has no page.
    assert!(read_odt(&odt("", &p("x"))).page.is_none());
}

#[test]
fn deep_nesting_keeps_the_text() {
    // Lists inside lists go past the depth cap of 64 and are flattened.
    let mut body = p("the core");
    for _ in 0..70 {
        body = format!("<text:list><text:list-item>{body}</text:list-item></text:list>");
    }
    let doc = read_odt(&odt("", &body));
    assert!(blocks_text(&doc.blocks).contains("the core"));
    let mut body = p("the table core");
    for _ in 0..70 {
        body = format!(
            "<table:table><table:table-row><table:table-cell>{body}</table:table-cell></table:table-row></table:table>"
        );
    }
    let doc = read_odt(&odt("", &body));
    assert!(blocks_text(&doc.blocks).contains("the table core"));
    let mut spans = String::from("wrapped");
    for _ in 0..200 {
        spans = format!(r#"<text:span text:style-name="x">{spans}</text:span>"#);
    }
    let doc = read_odt(&odt("", &p(&spans)));
    assert!(blocks_text(&doc.blocks).contains("wrapped"));
    let mut links = String::from("linked");
    for _ in 0..200 {
        links = format!(r##"<text:a xlink:href="#a">{links}</text:a>"##);
    }
    let doc = read_odt(&odt("", &p(&links)));
    assert!(blocks_text(&doc.blocks).contains("linked"));
    let mut sections = p("sectioned");
    for _ in 0..100 {
        sections = format!("<text:section>{sections}</text:section>");
    }
    assert!(blocks_text(&read_odt(&odt("", &sections)).blocks).contains("sectioned"));
}

#[test]
fn a_hostile_deep_document_is_refused_without_a_crash() {
    let depth = 200_000;
    let body = format!(
        "{}{}{}",
        "<text:list><text:list-item>".repeat(depth),
        p("deep"),
        "</text:list-item></text:list>".repeat(depth)
    );
    assert!(matches!(
        read(&odt("", &body), "odt", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
    let body = format!(
        "{}x{}",
        "<text:span>".repeat(depth),
        "</text:span>".repeat(depth)
    );
    assert!(matches!(
        read(&odt("", &p(&body)), "odt", None, &no_cancel),
        Err(Error::Damaged(_))
    ));
}

#[test]
fn a_table_of_tall_merged_cells_is_refused_quickly() {
    // One cell repeated 20,000 times, each spanning 65,535 rows, then 65,534
    // empty rows. Each empty row is cheap to read, but every one of them is
    // covered by all 20,000 merges; working out the grid used to take hours.
    let table = r#"<table:table table:name="T"><table:table-column/><table:table-row><table:table-cell table:number-columns-repeated="20000" table:number-rows-spanned="65535"/></table:table-row><table:table-row table:number-rows-repeated="65534"/></table:table>"#;
    let bytes = odt("", table);
    let start = std::time::Instant::now();
    let result = read(&bytes, "odt", None, &no_cancel);
    assert!(matches!(result, Err(Error::TooLarge(_))), "{result:?}");
    assert!(
        start.elapsed() < std::time::Duration::from_secs(10),
        "took {:?}",
        start.elapsed()
    );
}
