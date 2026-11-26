//! The markup of a MOBI book is HTML with a few of its own tags and
//! attributes. This turns them into what the HTML reader knows:
//!
//! - `<mbp:pagebreak/>` becomes an element that ends the page;
//! - `<a filepos=N>` becomes a link to `#fileposN`, and an anchor with that
//!   name is placed at byte `N` of the text;
//! - `<img recindex=N>` becomes `<img src="mobirec:N">`, which the book's
//!   resolver reads from the picture records.

use std::collections::BTreeSet;

use crate::model::Block;
use crate::normalise::traverse;

/// The scheme that stands for a picture record in the rewritten markup.
pub(super) const RECORD_SCHEME: &str = "mobirec:";

/// Most anchors that are placed, so that a hostile file with a link on every
/// few bytes cannot ask for millions.
const MAX_ANCHORS: usize = 1_000_000;

fn find_ci(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let end = hay.len().checked_sub(needle.len())?;
    (from..=end).find(|&i| hay[i..i + needle.len()].eq_ignore_ascii_case(needle))
}

/// The number in the bytes from `at`, after an optional quote.
fn number_at(raw: &[u8], at: usize) -> Option<(u64, usize)> {
    let mut i = at;
    if matches!(raw.get(i), Some(b'"' | b'\'')) {
        i += 1;
    }
    let start = i;
    let mut value = 0u64;
    while let Some(d) = raw.get(i).filter(|b| b.is_ascii_digit()) {
        value = value.checked_mul(10)?.checked_add(u64::from(d - b'0'))?;
        i += 1;
        if i - start > 18 {
            return None;
        }
    }
    (i > start).then_some((value, i))
}

/// The byte offsets that `filepos` attributes point at.
fn targets(raw: &[u8]) -> BTreeSet<usize> {
    let mut set = BTreeSet::new();
    let mut from = 0;
    while let Some(at) = find_ci(raw, b"filepos=", from) {
        from = at + 8;
        let preceded = at > 0 && raw[at - 1].is_ascii_whitespace();
        if let (true, Some((n, _))) = (preceded, number_at(raw, at + 8)) {
            if let Ok(n) = usize::try_from(n) {
                if n < raw.len() && set.len() < MAX_ANCHORS {
                    set.insert(n);
                }
            }
        }
    }
    set
}

/// The end of the tag that starts at `start` (just past its `>`), skipping
/// quoted values.
fn tag_end(raw: &[u8], start: usize) -> usize {
    let mut quote = 0u8;
    for (k, &b) in raw.iter().enumerate().skip(start + 1) {
        match quote {
            0 if b == b'"' || b == b'\'' => quote = b,
            0 if b == b'>' => return k + 1,
            q if b == q => quote = 0,
            _ => {}
        }
    }
    raw.len()
}

fn tag_name(tag: &[u8]) -> (bool, &[u8]) {
    let closing = tag.get(1) == Some(&b'/');
    let begin = 1 + usize::from(closing);
    let len = tag[begin.min(tag.len())..]
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || **b == b':' || **b == b'-')
        .count();
    (
        closing,
        &tag[begin.min(tag.len())..begin.min(tag.len()) + len],
    )
}

/// Rewrites one attribute of `tag`: `name=value` becomes what `make` gives
/// for the number in the value. Other attributes are kept.
fn rewrite_attr(tag: &[u8], name: &[u8], make: &dyn Fn(u64) -> String, out: &mut Vec<u8>) {
    let mut from = 0;
    while let Some(at) = find_ci(tag, name, from) {
        from = at + name.len();
        let preceded = at > 0 && tag[at - 1].is_ascii_whitespace();
        if !preceded || tag.get(at + name.len()) != Some(&b'=') {
            continue;
        }
        let value_at = at + name.len() + 1;
        if let Some((n, mut end)) = number_at(tag, value_at) {
            if matches!(tag.get(value_at), Some(b'"' | b'\'')) && tag.get(end) == tag.get(value_at)
            {
                end += 1;
            }
            out.extend_from_slice(&tag[..at]);
            out.extend_from_slice(make(n).as_bytes());
            out.extend_from_slice(&tag[end..]);
            return;
        }
    }
    out.extend_from_slice(tag);
}

fn rewrite_tag(tag: &[u8], out: &mut Vec<u8>) {
    let (closing, name) = tag_name(tag);
    if name.eq_ignore_ascii_case(b"mbp:pagebreak") {
        if !closing {
            out.extend_from_slice(b"<div style=\"page-break-after:always\"></div>");
        }
    } else if !closing && name.eq_ignore_ascii_case(b"img") {
        rewrite_attr(
            tag,
            b"recindex",
            &|n| format!("src=\"{RECORD_SCHEME}{n}\""),
            out,
        );
    } else if !closing && name.eq_ignore_ascii_case(b"a") {
        rewrite_attr(tag, b"filepos", &|n| format!("href=\"#filepos{n}\""), out);
    } else {
        out.extend_from_slice(tag);
    }
}

/// Rewrites the markup. `utf8` says that the text is UTF-8, so that an anchor
/// is never placed inside a character.
pub(super) fn prepare(raw: &[u8], utf8: bool) -> Vec<u8> {
    let targets = targets(raw);
    let mut pending = targets.iter().copied().peekable();
    let mut out = Vec::with_capacity(raw.len() + targets.len() * 24);
    let anchor = |n: usize, out: &mut Vec<u8>| {
        out.extend_from_slice(format!("<a id=\"filepos{n}\"></a>").as_bytes());
    };
    let mut i = 0;
    while i < raw.len() {
        let b = raw[i];
        // A target at a tag, or inside one, is placed before the tag.
        if b == b'<' {
            let end = tag_end(raw, i);
            while let Some(&t) = pending.peek() {
                if t >= end {
                    break;
                }
                pending.next();
                anchor(t, &mut out);
            }
            rewrite_tag(&raw[i..end], &mut out);
            i = end;
            continue;
        }
        while let Some(&t) = pending.peek() {
            if t > i {
                break;
            }
            pending.next();
            if t == i && !(utf8 && (0x80..0xC0).contains(&b)) {
                anchor(t, &mut out);
            }
        }
        out.push(b);
        i += 1;
    }
    out
}

/// Moves the anchors that stand alone in a paragraph, which is where a
/// target at the start of a block lands, onto the block after it: onto a
/// heading as its `id`, onto a paragraph as its first inlines.
pub(super) fn fold_anchors(blocks: &mut Vec<Block>) {
    use crate::model::Inline;
    traverse(
        blocks,
        &mut |list, _| {
            let old = std::mem::take(list);
            let mut out: Vec<Block> = Vec::with_capacity(old.len());
            // The anchors that wait for the next block.
            let mut carry: Vec<Inline> = Vec::new();
            let mut iter = old.into_iter().peekable();
            while let Some(mut block) = iter.next() {
                if !carry.is_empty() {
                    let front = std::mem::take(&mut carry);
                    match &mut block {
                        Block::Heading {
                            id, content: inner, ..
                        } => {
                            let mut names = front.into_iter();
                            if id.is_none() {
                                if let Some(Inline::Anchor(name)) = names.next() {
                                    *id = Some(name);
                                }
                            }
                            let mut front: Vec<Inline> = names.collect();
                            front.append(inner);
                            *inner = front;
                        }
                        Block::Paragraph { content: inner, .. } => {
                            let mut front = front;
                            front.append(inner);
                            *inner = front;
                        }
                        _ => {}
                    }
                }
                let only_anchors = matches!(
                    &block,
                    Block::Paragraph { content, .. }
                        if !content.is_empty() && content.iter().all(|x| matches!(x, Inline::Anchor(_)))
                );
                let target_ok = matches!(
                    iter.peek(),
                    Some(Block::Heading { .. } | Block::Paragraph { .. })
                );
                if only_anchors && target_ok {
                    if let Block::Paragraph { content, .. } = block {
                        carry = content;
                    }
                    continue;
                }
                out.push(block);
            }
            *list = out;
        },
        &mut |_, _, _| {},
    );
}
