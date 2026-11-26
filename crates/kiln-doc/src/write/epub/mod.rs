//! EPUB 3 writer, with an EPUB 2 NCX for older readers.
//!
//! The book is split into chapters at level-1 headings (a book without one
//! is a single chapter). `nav.xhtml` and `toc.ncx` list the chapters, notes
//! become endnotes in `notes.xhtml`, and pictures go in `media/`. The same
//! document always gives the same bytes: every entry has the same date, and
//! the book's `urn:uuid` is a hash of its content.

mod package;

use std::collections::HashMap;

use super::html::{EpubMode, HtmlWriter};
use super::plain_inlines;
use crate::error::Result;
use crate::media::extension_for_mime;
use crate::model::{Block, Document, Inline};
use crate::xml::escape;
use crate::zipped::Writer;
use package::{ContentHash, ManifestItem, NavEntry};

const NOTES_FILE: &str = "notes.xhtml";
const DIR: &str = "EPUB/";

/// Writes `doc` as an EPUB file.
pub fn write_epub(doc: &Document) -> Result<Vec<u8>> {
    let flat = crate::model::without_floats(doc);
    let doc = flat.as_ref().unwrap_or(doc);
    let title = book_title(doc);
    let shown_title = doc
        .meta
        .title
        .as_deref()
        .map(squash)
        .filter(|t| !t.is_empty() && !doc.meta.title_is_fallback);
    let language = doc
        .meta
        .language
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .unwrap_or("en");

    // The title is shown once. A first heading that says it already shows it.
    let title_block = shown_title
        .filter(|t| !starts_with_title(&doc.blocks, t))
        .map(|t| Block::Heading {
            level: 1,
            content: vec![Inline::Text {
                text: t,
                style: Default::default(),
            }],
            id: None,
        });
    let mut all: Vec<&Block> = Vec::with_capacity(doc.blocks.len() + 1);
    all.extend(title_block.as_ref());
    all.extend(doc.blocks.iter());
    let chapters = split(&all);

    let pictures: Vec<String> = doc
        .media
        .items()
        .iter()
        .enumerate()
        .map(|(i, m)| format!("media/image{}.{}", i + 1, extension_for_mime(&m.mime)))
        .collect();
    let files: Vec<String> = (1..=chapters.len())
        .map(|n| format!("ch{n}.xhtml"))
        .collect();
    let mut anchors: HashMap<String, String> = HashMap::new();
    for (chapter, file) in chapters.iter().zip(&files) {
        collect_anchors(chapter, file, &mut anchors);
    }

    // The pages, and the notes that they collect.
    let mut pages: Vec<String> = Vec::with_capacity(chapters.len());
    let mut notes: Vec<(&[Block], String)> = Vec::new();
    for (chapter, file) in chapters.iter().zip(&files) {
        let mode = EpubMode {
            pictures: &pictures,
            note_base: notes.len(),
            file,
            notes_file: NOTES_FILE,
            anchors: &anchors,
        };
        let mut w = HtmlWriter::for_epub(&doc.media, mode);
        for block in chapter {
            w.block(block);
        }
        let body = std::mem::take(&mut w.out);
        notes.extend(w.take_notes().into_iter().map(|n| (n, file.clone())));
        pages.push(page(&chapter_label(chapter, &title), language, &body));
    }
    let notes_page = (!notes.is_empty()).then(|| {
        let mut body = String::from(
            "<section class=\"endnotes\" epub:type=\"endnotes\" role=\"doc-endnotes\">\n<h2>Notes</h2>\n<ol>\n",
        );
        // Writing a note may add more notes, so the list is read by index.
        let mut i = 0;
        while i < notes.len() {
            let (blocks, from) = (notes[i].0, notes[i].1.clone());
            let n = i + 1;
            let mode = EpubMode {
                pictures: &pictures,
                note_base: notes.len(),
                file: NOTES_FILE,
                notes_file: NOTES_FILE,
                anchors: &anchors,
            };
            let mut w = HtmlWriter::for_epub(&doc.media, mode);
            let back = format!(
                " <a class=\"fnback\" epub:type=\"backlink\" role=\"doc-backlink\" href=\"{from}#fnref{n}\">\u{21a9}</a>"
            );
            w.out.push_str(&format!(
                "<li id=\"fn{n}\" epub:type=\"footnote\" role=\"doc-endnote\">"
            ));
            w.note_body(blocks, &back);
            w.out.push_str("</li>\n");
            body.push_str(&w.out);
            notes.extend(
                w.take_notes()
                    .into_iter()
                    .map(|nested| (nested, NOTES_FILE.to_string())),
            );
            i += 1;
        }
        body.push_str("</ol>\n</section>\n");
        page("Notes", language, &body)
    });

    // The navigation: one entry for each chapter.
    let entries: Vec<NavEntry> = chapters
        .iter()
        .zip(&files)
        .map(|(chapter, file)| NavEntry {
            label: chapter_label(chapter, &title),
            href: match chapter.first() {
                Some(Block::Heading {
                    level: 1,
                    id: Some(id),
                    ..
                }) => format!("{file}#{id}"),
                _ => file.clone(),
            },
        })
        .collect();

    // The content decides the identifier.
    let mut hash = ContentHash::new();
    hash.part(title.as_bytes());
    hash.part(language.as_bytes());
    for a in &doc.meta.authors {
        hash.part(a.as_bytes());
    }
    hash.part(doc.meta.date.as_deref().unwrap_or("").as_bytes());
    for p in pages.iter().chain(notes_page.iter()) {
        hash.part(p.as_bytes());
    }
    for item in doc.media.items() {
        hash.part(item.mime.as_bytes());
        hash.part(&item.bytes);
    }
    let uuid = hash.uuid();

    let mut manifest = vec![
        item("nav", "nav.xhtml", "application/xhtml+xml", Some("nav")),
        item("ncx", "toc.ncx", "application/x-dtbncx+xml", None),
        item("css", "style.css", "text/css", None),
    ];
    let mut spine: Vec<&str> = Vec::new();
    let ids: Vec<String> = (1..=chapters.len()).map(|n| format!("ch{n}")).collect();
    for (id, file) in ids.iter().zip(&files) {
        manifest.push(item(id, file, "application/xhtml+xml", None));
        spine.push(id);
    }
    if notes_page.is_some() {
        manifest.push(item("notes", NOTES_FILE, "application/xhtml+xml", None));
        spine.push("notes");
    }
    for (i, (m, path)) in doc.media.items().iter().zip(&pictures).enumerate() {
        manifest.push(item(&format!("img{}", i + 1), path, &m.mime, None));
    }
    let authors: Vec<String> = doc
        .meta
        .authors
        .iter()
        .map(|a| squash(a))
        .filter(|a| !a.is_empty())
        .collect();
    let opf = package::opf(
        &package::Meta {
            uuid: &uuid,
            title: &title,
            authors: &authors,
            language,
            date: doc
                .meta
                .date
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty()),
        },
        &manifest,
        &spine,
    );

    let mut zip = Writer::new();
    zip.stored("mimetype", b"application/epub+zip");
    zip.deflated("META-INF/container.xml", package::CONTAINER.as_bytes());
    zip.deflated(&format!("{DIR}package.opf"), opf.as_bytes());
    zip.deflated(
        &format!("{DIR}nav.xhtml"),
        package::nav(&title, language, &entries).as_bytes(),
    );
    zip.deflated(
        &format!("{DIR}toc.ncx"),
        package::ncx(&uuid, &title, &entries).as_bytes(),
    );
    zip.deflated(&format!("{DIR}style.css"), package::STYLE.as_bytes());
    for (file, page) in files.iter().zip(&pages) {
        zip.deflated(&format!("{DIR}{file}"), page.as_bytes());
    }
    if let Some(notes_page) = &notes_page {
        zip.deflated(&format!("{DIR}{NOTES_FILE}"), notes_page.as_bytes());
    }
    for (m, path) in doc.media.items().iter().zip(&pictures) {
        let name = format!("{DIR}{path}");
        if m.mime == "image/svg+xml" {
            zip.deflated(&name, &m.bytes);
        } else {
            zip.stored(&name, &m.bytes);
        }
    }
    Ok(zip.finish())
}

fn item(id: &str, href: &str, media_type: &str, properties: Option<&'static str>) -> ManifestItem {
    ManifestItem {
        id: id.to_string(),
        href: href.to_string(),
        media_type: media_type.to_string(),
        properties,
    }
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The title that the package states: the metadata's, else the first
/// heading's text.
fn book_title(doc: &Document) -> String {
    let from_meta = doc
        .meta
        .title
        .as_deref()
        .map(squash)
        .filter(|t| !t.is_empty());
    from_meta
        .or_else(|| {
            doc.blocks.iter().find_map(|b| match b {
                Block::Heading { content, .. } => {
                    Some(squash(&plain_inlines(content))).filter(|t| !t.is_empty())
                }
                _ => None,
            })
        })
        .unwrap_or_else(|| "Untitled".to_string())
}

/// Whether the first block is a level-1 heading with the text `title`.
fn starts_with_title(blocks: &[Block], title: &str) -> bool {
    matches!(
        blocks.first(),
        Some(Block::Heading { level: 1, content, .. }) if squash(&plain_inlines(content)) == title
    )
}

/// The chapters: a new one starts at each level-1 heading, unless the one
/// before it is empty. A page break just before the heading is the boundary
/// itself, so it is not kept.
fn split<'a>(blocks: &[&'a Block]) -> Vec<Vec<&'a Block>> {
    let mut chapters: Vec<Vec<&Block>> = vec![Vec::new()];
    for &block in blocks {
        if matches!(block, Block::Heading { level: 1, .. }) {
            let current = chapters.last_mut().expect("there is always a chapter");
            if matches!(current.last(), Some(Block::PageBreak)) {
                current.pop();
            }
            if !current.is_empty() {
                chapters.push(Vec::new());
            }
        }
        if let Some(current) = chapters.last_mut() {
            current.push(block);
        }
    }
    chapters
}

/// The name that the navigation gives a chapter.
fn chapter_label(chapter: &[&Block], title: &str) -> String {
    match chapter.first() {
        Some(Block::Heading {
            level: 1, content, ..
        }) => Some(squash(&plain_inlines(content))).filter(|t| !t.is_empty()),
        _ => None,
    }
    .unwrap_or_else(|| title.to_string())
}

/// Records which file holds each heading id and each
/// anchor, so that a link to one from another chapter can name that file.
fn collect_anchors(chapter: &[&Block], file: &str, map: &mut HashMap<String, String>) {
    enum Work<'a> {
        Block(&'a Block),
        Inlines(&'a [Inline]),
    }
    let mut stack: Vec<Work<'_>> = chapter.iter().rev().map(|b| Work::Block(b)).collect();
    while let Some(work) = stack.pop() {
        match work {
            Work::Block(block) => match block {
                Block::Heading { content, id, .. } => {
                    if let Some(id) = id {
                        map.entry(id.clone()).or_insert_with(|| file.to_string());
                    }
                    stack.push(Work::Inlines(content));
                }
                Block::Paragraph { content, .. } => stack.push(Work::Inlines(content)),
                Block::List { items, .. } => {
                    stack.extend(items.iter().flatten().map(Work::Block));
                }
                Block::Table(table) => {
                    stack.push(Work::Inlines(&table.caption));
                    stack.extend(
                        table
                            .rows
                            .iter()
                            .flatten()
                            .flat_map(|c| &c.blocks)
                            .map(Work::Block),
                    );
                }
                Block::Quote(inner) => stack.extend(inner.iter().map(Work::Block)),
                Block::Styled { block, .. } => stack.push(Work::Block(block)),
                Block::Code { .. } | Block::Rule | Block::PageBreak => {}
            },
            Work::Inlines(list) => {
                for inline in list {
                    match inline {
                        Inline::Anchor(name) => {
                            map.entry(name.clone()).or_insert_with(|| file.to_string());
                        }
                        Inline::Link { content, .. } | Inline::Span { content, .. } => {
                            stack.push(Work::Inlines(content))
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

/// Whether `c` may appear in an XML document.
fn valid_xml_char(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}'
    )
}

/// One XHTML page around `body`. Characters that XML cannot hold are dropped.
fn page(title: &str, language: &str, body: &str) -> String {
    let body: String = body.chars().filter(|&c| valid_xml_char(c)).collect();
    let l = crate::xml::escape_attr(language);
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" lang=\"{l}\" xml:lang=\"{l}\">\n<head>\n<meta charset=\"utf-8\"/>\n<title>{}</title>\n<link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/>\n</head>\n<body>\n{body}</body>\n</html>\n",
        escape(title)
    )
}
