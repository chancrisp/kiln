//! The files of an EPUB that are not chapters: the container, the package
//! document, the navigation document, the NCX and the style sheet.

use std::fmt::Write as _;

use crate::xml::{escape, escape_attr};

pub(super) const STYLE: &str = "\
body { font-family: serif; line-height: 1.4; }
h1, h2, h3, h4, h5, h6 { line-height: 1.25; }
img { max-width: 100%; height: auto; }
blockquote { margin: 1em 0 1em 1.5em; padding-left: 1em; border-left: 3px solid #c0c0c0; }
pre { white-space: pre-wrap; }
code, pre { font-family: monospace; }
table { border-collapse: collapse; }
th, td { border: 1px solid #a0a0a0; padding: 0.2em 0.5em; vertical-align: top; }
caption { font-style: italic; }
sup.fnref { font-size: 0.75em; }
";

/// The date that every package states as its last change, so that the same
/// document always gives the same bytes.
const MODIFIED: &str = "2000-01-01T00:00:00Z";

/// A plain 128-bit hash of the content, made of two FNV-style lanes. It names
/// the book; it protects nothing.
pub(super) struct ContentHash(u64, u64);

impl ContentHash {
    pub(super) fn new() -> Self {
        ContentHash(0xcbf2_9ce4_8422_2325, 0x9e37_79b9_7f4a_7c15)
    }

    pub(super) fn update(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
            self.1 = (self.1.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
    }

    /// Takes in one part of the content, with its length so that the parts
    /// cannot run together.
    pub(super) fn part(&mut self, bytes: &[u8]) {
        self.update(&(bytes.len() as u64).to_le_bytes());
        self.update(bytes);
    }

    /// The hash as a UUID with the version and variant bits of a random one.
    pub(super) fn uuid(&self) -> String {
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&self.0.to_be_bytes());
        b[8..].copy_from_slice(&self.1.to_be_bytes());
        b[6] = (b[6] & 0x0f) | 0x40;
        b[8] = (b[8] & 0x3f) | 0x80;
        let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
        format!(
            "{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        )
    }
}

pub(super) const CONTAINER: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
<container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\">\n\
<rootfiles>\n<rootfile full-path=\"EPUB/package.opf\" media-type=\"application/oebps-package+xml\"/>\n</rootfiles>\n</container>\n";

/// One entry of the navigation: a label and the file (with an anchor) that it
/// leads to.
pub(super) struct NavEntry {
    pub(super) label: String,
    pub(super) href: String,
}

/// One file of the package's manifest.
pub(super) struct ManifestItem {
    pub(super) id: String,
    pub(super) href: String,
    pub(super) media_type: String,
    pub(super) properties: Option<&'static str>,
}

pub(super) struct Meta<'a> {
    pub(super) uuid: &'a str,
    pub(super) title: &'a str,
    pub(super) authors: &'a [String],
    pub(super) language: &'a str,
    pub(super) date: Option<&'a str>,
}

pub(super) fn opf(meta: &Meta<'_>, manifest: &[ManifestItem], spine: &[&str]) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"pub-id\" xml:lang=\"{}\">\n<metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n",
        escape_attr(meta.language)
    );
    let _ = writeln!(
        out,
        "<dc:identifier id=\"pub-id\">urn:uuid:{}</dc:identifier>",
        meta.uuid
    );
    let _ = writeln!(out, "<dc:title>{}</dc:title>", escape(meta.title));
    let _ = writeln!(out, "<dc:language>{}</dc:language>", escape(meta.language));
    for author in meta.authors {
        let _ = writeln!(out, "<dc:creator>{}</dc:creator>", escape(author));
    }
    if let Some(date) = meta.date {
        let _ = writeln!(out, "<dc:date>{}</dc:date>", escape(date));
    }
    let _ = writeln!(
        out,
        "<meta property=\"dcterms:modified\">{MODIFIED}</meta>\n</metadata>\n<manifest>"
    );
    for item in manifest {
        let _ = write!(
            out,
            "<item id=\"{}\" href=\"{}\" media-type=\"{}\"",
            escape_attr(&item.id),
            escape_attr(&item.href),
            escape_attr(&item.media_type)
        );
        if let Some(p) = item.properties {
            let _ = write!(out, " properties=\"{p}\"");
        }
        out.push_str("/>\n");
    }
    out.push_str("</manifest>\n<spine toc=\"ncx\">\n");
    for id in spine {
        let _ = writeln!(out, "<itemref idref=\"{}\"/>", escape_attr(id));
    }
    out.push_str("</spine>\n</package>\n");
    out
}

pub(super) fn nav(title: &str, language: &str, entries: &[NavEntry]) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" lang=\"{l}\" xml:lang=\"{l}\">\n<head>\n<meta charset=\"utf-8\"/>\n<title>{}</title>\n</head>\n<body>\n<nav epub:type=\"toc\" id=\"toc\">\n<ol>\n",
        escape(title),
        l = escape_attr(language)
    );
    for e in entries {
        let _ = writeln!(
            out,
            "<li><a href=\"{}\">{}</a></li>",
            escape_attr(&e.href),
            escape(&e.label)
        );
    }
    out.push_str("</ol>\n</nav>\n</body>\n</html>\n");
    out
}

pub(super) fn ncx(uuid: &str, title: &str, entries: &[NavEntry]) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\">\n<head>\n<meta name=\"dtb:uid\" content=\"urn:uuid:{uuid}\"/>\n<meta name=\"dtb:depth\" content=\"1\"/>\n<meta name=\"dtb:totalPageCount\" content=\"0\"/>\n<meta name=\"dtb:maxPageNumber\" content=\"0\"/>\n</head>\n<docTitle><text>{}</text></docTitle>\n<navMap>\n",
        escape(title)
    );
    for (i, e) in entries.iter().enumerate() {
        let n = i + 1;
        let _ = writeln!(
            out,
            "<navPoint id=\"np{n}\" playOrder=\"{n}\"><navLabel><text>{}</text></navLabel><content src=\"{}\"/></navPoint>",
            escape(&e.label),
            escape_attr(&e.href)
        );
    }
    out.push_str("</navMap>\n</ncx>\n");
    out
}
