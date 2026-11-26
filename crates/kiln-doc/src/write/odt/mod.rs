//! ODT writer: a package that LibreOffice and Pandoc open.
//!
//! The same model always gives the same bytes. Zip entries carry a fixed
//! date, and every style, list and picture name is a counter.

mod body;
mod styles;

use std::fmt::Write as _;

use super::docx::{is_w3cdtf, paper_for_locale};
use crate::model::Document;
use crate::xml::escape;
use crate::zipped::Writer;
use body::Body;

pub(super) const XML_HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";
const MIME: &str = "application/vnd.oasis.opendocument.text";
pub(super) const NS: &str = "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" \
     xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" \
     xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" \
     xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" \
     xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\" \
     xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\" \
     xmlns:svg=\"urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0\" \
     xmlns:meta=\"urn:oasis:names:tc:opendocument:xmlns:meta:1.0\" \
     xmlns:xlink=\"http://www.w3.org/1999/xlink\" \
     xmlns:dc=\"http://purl.org/dc/elements/1.1/\"";

/// A length in points as the file writes it: the shortest form, with no more
/// than three decimals.
pub(super) fn pt(v: f32) -> String {
    format!("{}pt", (f64::from(v) * 1000.0).round() / 1000.0)
}

/// Writes `doc` as an ODT file.
pub fn write_odt(doc: &Document) -> Vec<u8> {
    let page = doc.page.unwrap_or_else(paper_for_locale);
    let mut w = Body::new(&doc.media, page);
    let mut text = String::new();
    w.blocks(&doc.blocks, &mut text);
    let content = w.content_xml(&text);

    let mut manifest = format!(
        "{XML_HEAD}<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" \
         manifest:version=\"1.3\">\
         <manifest:file-entry manifest:full-path=\"/\" manifest:version=\"1.3\" manifest:media-type=\"{MIME}\"/>"
    );
    for part in ["content.xml", "styles.xml", "meta.xml"] {
        let _ = write!(
            manifest,
            "<manifest:file-entry manifest:full-path=\"{part}\" manifest:media-type=\"text/xml\"/>"
        );
    }
    for (name, mime, _) in &w.images {
        let _ = write!(
            manifest,
            "<manifest:file-entry manifest:full-path=\"Pictures/{name}\" manifest:media-type=\"{mime}\"/>"
        );
    }
    manifest.push_str("</manifest:manifest>");

    let mut zip = Writer::new();
    // The type comes first and is stored, so that a file can be recognised
    // from its first bytes.
    zip.stored("mimetype", MIME.as_bytes());
    zip.deflated("META-INF/manifest.xml", manifest.as_bytes());
    zip.deflated("content.xml", content.as_bytes());
    zip.deflated(
        "styles.xml",
        styles::styles_xml(&page, doc.running.as_deref()).as_bytes(),
    );
    zip.deflated("meta.xml", meta_xml(doc).as_bytes());
    for (name, _, bytes) in &w.images {
        zip.deflated(&format!("Pictures/{name}"), bytes);
    }
    zip.finish()
}

fn meta_xml(doc: &Document) -> String {
    let mut out =
        format!("{XML_HEAD}<office:document-meta {NS} office:version=\"1.3\"><office:meta>");
    let m = &doc.meta;
    if let Some(t) = m.title.as_deref().filter(|t| !t.is_empty()) {
        let _ = write!(out, "<dc:title>{}</dc:title>", escape(t));
    }
    if let Some(l) = m.language.as_deref().filter(|l| !l.is_empty()) {
        let _ = write!(out, "<dc:language>{}</dc:language>", escape(l));
    }
    if !m.authors.is_empty() {
        let _ = write!(
            out,
            "<dc:creator>{}</dc:creator>",
            escape(&m.authors.join("; "))
        );
    }
    if let Some(d) = m.date.as_deref().map(str::trim).filter(|d| is_w3cdtf(d)) {
        let _ = write!(
            out,
            "<meta:creation-date>{}</meta:creation-date>",
            escape(d)
        );
    }
    out.push_str("</office:meta></office:document-meta>");
    out
}
