//! Fields. Only the target of a HYPERLINK is read from the instruction; the
//! shown result is kept as text, and nothing that an instruction names is
//! fetched or included.

use super::Rtf;
use crate::model::Inline;
use crate::read::clean_href;

/// A field that is being read.
#[derive(Debug, Default)]
pub(super) struct Field {
    pub(super) inst: String,
    href: Option<String>,
    /// Where the result starts among the paragraph's inlines.
    start: usize,
    serial: u64,
}

impl Rtf<'_> {
    /// The result of a field starts: finds out if it is a link.
    pub(super) fn start_result(&mut self) {
        self.flush_run();
        let start = self.ctxs.last().map_or(0, |c| c.inlines.len());
        let serial = self.serial;
        let href = self.fields.last().and_then(|f| hyperlink_target(&f.inst));
        self.gs_mut().in_link = href.is_some();
        if let Some(field) = self.fields.last_mut() {
            field.href = href;
            field.start = start;
            field.serial = serial;
        }
    }

    /// The result of a field ends: a link's text goes into a link.
    pub(super) fn end_result(&mut self) {
        self.flush_run();
        let serial = self.serial;
        let Some(field) = self.fields.last_mut() else {
            return;
        };
        let Some(href) = field.href.take() else {
            return;
        };
        let start = if field.serial == serial {
            field.start
        } else {
            0
        };
        let Some(ctx) = self.ctxs.last_mut() else {
            return;
        };
        let start = start.min(ctx.inlines.len());
        let content: Vec<Inline> = ctx.inlines.drain(start..).collect();
        if !content.is_empty() {
            ctx.inlines.push(Inline::Link { href, content });
        }
    }
}

/// The words of a field instruction, with quoted strings kept whole.
fn split_instruction(inst: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut had = false;
    for c in inst.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                had = true;
            }
            c if c.is_whitespace() && !quoted => {
                if had || !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                    had = false;
                }
            }
            c => cur.push(c),
        }
    }
    if had || !cur.is_empty() {
        words.push(cur);
    }
    words
}

/// The link that a HYPERLINK instruction names: an address that a document
/// may carry, or `#bookmark`. Any other field, and any other kind of address
/// (a file, a script), gives `None`.
pub(super) fn hyperlink_target(inst: &str) -> Option<String> {
    let words = split_instruction(inst);
    let mut it = words.iter();
    if !it.next()?.eq_ignore_ascii_case("hyperlink") {
        return None;
    }
    let mut url: Option<&str> = None;
    let mut anchor: Option<&str> = None;
    while let Some(w) = it.next() {
        match w.to_ascii_lowercase().as_str() {
            "\\l" => anchor = it.next().map(String::as_str),
            "\\o" | "\\t" => {
                it.next();
            }
            s if s.starts_with('\\') => {}
            _ => {
                if url.is_none() {
                    url = Some(w);
                }
            }
        }
    }
    match (url, anchor) {
        (Some(u), Some(a)) if !a.is_empty() => clean_href(&format!("{u}#{a}")),
        (Some(u), _) => clean_href(u),
        (None, Some(a)) if !a.is_empty() => clean_href(&format!("#{a}")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::hyperlink_target;

    #[test]
    fn instructions() {
        let t = |s: &str| hyperlink_target(s);
        assert_eq!(
            t(r#" HYPERLINK "https://a.example/x" \o "tip" "#).as_deref(),
            Some("https://a.example/x")
        );
        assert_eq!(t(r#"HYPERLINK \l "mark""#).as_deref(), Some("#mark"));
        assert_eq!(
            t(r#"hyperlink "https://a.example/" \l "m""#).as_deref(),
            Some("https://a.example/#m")
        );
        assert_eq!(
            t("HYPERLINK mailto:a@b.example").as_deref(),
            Some("mailto:a@b.example")
        );
        for bad in [
            r#"INCLUDEPICTURE "http://x/y.png" \d"#,
            r#"HYPERLINK "javascript:alert(1)""#,
            r#"HYPERLINK "file:///c:/x""#,
            r#"HYPERLINK "C:\x.doc""#,
            "HYPERLINK",
            "",
        ] {
            assert_eq!(t(bad), None, "{bad}");
        }
    }
}
