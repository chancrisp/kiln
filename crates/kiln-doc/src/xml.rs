//! Guarded XML parsing and escaping.

use std::borrow::Cow;

use crate::error::{Error, Result};
use crate::limits::MAX_XML_DEPTH;

/// Whether the elements in `text` nest deeper than [`MAX_XML_DEPTH`]. It reads
/// tags only and does not check that the text is well formed.
fn too_deep(text: &str) -> bool {
    let b = text.as_bytes();
    let find = |from: usize, pat: &[u8]| -> usize {
        b.get(from..)
            .and_then(|s| s.windows(pat.len()).position(|w| w == pat))
            .map_or(b.len(), |p| from + p + pat.len())
    };
    let mut depth = 0usize;
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &b[i + 1..];
        if rest.starts_with(b"!--") {
            i = find(i + 4, b"-->");
        } else if rest.starts_with(b"![CDATA[") {
            i = find(i + 9, b"]]>");
        } else if rest.starts_with(b"?") {
            i = find(i + 2, b"?>");
        } else if rest.starts_with(b"!") {
            // A type declaration is refused by the parser.
            return false;
        } else if rest.starts_with(b"/") {
            depth = depth.saturating_sub(1);
            i = find(i + 2, b">");
        } else {
            let mut quote = 0u8;
            let mut j = i + 1;
            while j < b.len() {
                match b[j] {
                    q @ (b'"' | b'\'') if quote == 0 => quote = q,
                    q if q == quote => quote = 0,
                    b'>' if quote == 0 => break,
                    _ => {}
                }
                j += 1;
            }
            if !(j > i + 1 && b[j - 1] == b'/') {
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    return true;
                }
            }
            i = j + 1;
        }
    }
    false
}

/// Parses `text` as XML. A document type declaration is refused, which rules
/// out external entities and entity expansion. Nesting deeper than
/// [`MAX_XML_DEPTH`] is refused too: roxmltree's parser itself recurses once
/// per element level (a file nested 400 deep overflowed a 2 MB stack in a
/// debug build, with the guard off), so this guards the parser, not Kiln's
/// own walks, which are iterative or capped at the depth limit.
pub fn parse(text: &str) -> Result<roxmltree::Document<'_>> {
    if too_deep(text) {
        return Err(Error::Damaged("the XML is nested too deeply".into()));
    }
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: 20_000_000,
    };
    roxmltree::Document::parse_with_options(text, options)
        .map_err(|e| Error::Damaged(e.to_string()))
}

fn valid_xml_char(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}'
    )
}

fn escape_with(s: &str, attr: bool) -> Cow<'_, str> {
    let needs = |c: char| {
        matches!(c, '&' | '<' | '>')
            || !valid_xml_char(c)
            || (attr && matches!(c, '"' | '\'' | '\t' | '\n' | '\r'))
    };
    if !s.chars().any(needs) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 16);
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attr => out.push_str("&quot;"),
            '\'' if attr => out.push_str("&apos;"),
            '\t' if attr => out.push_str("&#9;"),
            '\n' if attr => out.push_str("&#10;"),
            '\r' if attr => out.push_str("&#13;"),
            c if !valid_xml_char(c) => {}
            c => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// Escapes text for an element's content. Characters that XML cannot hold
/// are dropped.
pub fn escape(s: &str) -> Cow<'_, str> {
    escape_with(s, false)
}

/// Escapes text for an attribute value in single or double quotes.
pub fn escape_attr(s: &str) -> Cow<'_, str> {
    escape_with(s, true)
}
