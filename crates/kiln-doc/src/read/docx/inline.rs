//! The inline content of one paragraph, and the small helpers on it.

use super::super::clean_href;
use crate::model::{Inline, Style};

pub(super) enum FrameKind {
    Root,
    Link(String),
    Field {
        instr: String,
        in_instr: bool,
        href: Option<String>,
    },
}

pub(super) struct Frame {
    pub(super) kind: FrameKind,
    pub(super) inlines: Vec<Inline>,
}

pub(super) struct ParaCtx {
    pub(super) frames: Vec<Frame>,
    /// Positions in the root's inlines where a page break fell.
    pub(super) splits: Vec<usize>,
    pub(super) rule: bool,
    pub(super) ignored_fields: usize,
}

impl ParaCtx {
    pub(super) fn new() -> ParaCtx {
        ParaCtx {
            frames: vec![Frame {
                kind: FrameKind::Root,
                inlines: Vec::new(),
            }],
            splits: Vec::new(),
            rule: false,
            ignored_fields: 0,
        }
    }

    pub(super) fn push(&mut self, inline: Inline) {
        if let Some(top) = self.frames.last_mut() {
            top.inlines.push(inline);
        }
    }

    pub(super) fn push_text(&mut self, text: &str, style: Style) {
        let in_instr = matches!(
            self.frames.last().map(|f| &f.kind),
            Some(FrameKind::Field { in_instr: true, .. })
        );
        if !text.is_empty() && !in_instr {
            self.push(Inline::Text {
                text: text.to_string(),
                style,
            });
        }
    }

    pub(super) fn close_to(&mut self, len: usize) {
        while self.frames.len() > len.max(1) {
            let Some(frame) = self.frames.pop() else {
                break;
            };
            let href = match frame.kind {
                FrameKind::Link(href) => Some(href),
                FrameKind::Field { href, .. } => href,
                FrameKind::Root => None,
            };
            match href {
                Some(href) if !frame.inlines.is_empty() => self.push(Inline::Link {
                    href,
                    content: frame.inlines,
                }),
                _ => {
                    if let Some(top) = self.frames.last_mut() {
                        top.inlines.extend(frame.inlines);
                    }
                }
            }
        }
    }

    pub(super) fn finish(mut self) -> (Vec<Inline>, Vec<usize>, bool) {
        self.close_to(1);
        let inlines = self.frames.pop().map(|f| f.inlines).unwrap_or_default();
        (inlines, self.splits, self.rule)
    }
}

/// The target of a HYPERLINK field instruction.
pub(super) fn field_href(instr: &str) -> Option<String> {
    let rest = instr.trim_start();
    let head = rest.get(..9)?;
    if !head.eq_ignore_ascii_case("hyperlink") {
        return None;
    }
    let mut tokens: Vec<(bool, String)> = Vec::new();
    let mut chars = rest[9..].chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '"' {
            chars.next();
            let mut s = String::new();
            for c in chars.by_ref() {
                if c == '"' {
                    break;
                }
                s.push(c);
            }
            tokens.push((true, s));
        } else {
            let mut s = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                s.push(c);
                chars.next();
            }
            tokens.push((false, s));
        }
    }
    let (mut url, mut anchor) = (None, None);
    let mut i = 0;
    while i < tokens.len() {
        let (quoted, tok) = &tokens[i];
        if !quoted && tok.starts_with('\\') {
            if tok.eq_ignore_ascii_case("\\l") {
                anchor = tokens.get(i + 1).map(|t| t.1.clone());
            }
            i += 2;
            continue;
        }
        if url.is_none() {
            url = Some(tok.clone());
        }
        i += 1;
    }
    let target = match (url, anchor) {
        (Some(u), Some(a)) if !u.is_empty() => format!("{u}#{a}"),
        (Some(u), _) if !u.is_empty() => u,
        (_, Some(a)) => format!("#{a}"),
        _ => return None,
    };
    clean_href(&target)
}

pub(super) fn css_pt(style: &str, prop: &str) -> Option<f32> {
    let value = style
        .split(';')
        .filter_map(|d| d.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(prop))?
        .1
        .trim();
    let split = value
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .unwrap_or(value.len());
    let n: f32 = value[..split].parse().ok()?;
    let pt = match value[split..].trim() {
        "pt" | "" => n,
        "px" => n * 0.75,
        "in" => n * 72.0,
        "cm" => n * 72.0 / 2.54,
        "mm" => n * 72.0 / 25.4,
        _ => return None,
    };
    (pt > 0.0 && pt.is_finite()).then_some(pt)
}

pub(super) fn is_blank(inlines: &[Inline]) -> bool {
    inlines.iter().all(|i| match i {
        Inline::Text { text, .. } => text.trim().is_empty(),
        Inline::Break | Inline::Anchor(_) => true,
        _ => false,
    })
}

pub(super) fn set(style: &mut Style, bit: Style, on: bool) {
    if on {
        style.insert(bit);
    } else {
        style.remove(bit);
    }
}

pub(super) fn pending_anchors(names: Vec<String>) -> Vec<Inline> {
    names.into_iter().map(Inline::Anchor).collect()
}

pub(super) fn plain_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for i in inlines {
        match i {
            Inline::Text { text, .. } => out.push_str(text),
            Inline::Link { content, .. } => out.push_str(&plain_text(content)),
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::Break => out.push(' '),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// The text of a code paragraph: line breaks become newlines.
pub(super) fn code_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for i in inlines {
        match i {
            Inline::Text { text, .. } => out.push_str(text),
            Inline::Link { content, .. } => out.push_str(&code_text(content)),
            Inline::Break => out.push('\n'),
            _ => {}
        }
    }
    out
}
