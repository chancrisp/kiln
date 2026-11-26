//! HTML, read with scraper (html5ever). The walk uses an explicit stack, so
//! the depth of the page cannot overflow the call stack, and containers
//! nest in the model only down to [`MAX_DEPTH`].
//!
//! Dropped: script, style, template, iframe, object, form controls, nav and
//! the page's head. Pictures come from `data:` URIs and from the resolver
//! only; the resolver decides what a relative path may reach.

use std::collections::{HashMap, HashSet};

use ego_tree::iter::Edge;
use ego_tree::{NodeId, NodeRef};
use scraper::node::Element;
use scraper::{Html, Node};

use super::{clean_href, resolve_notes, NOTE_MARK, NOTE_TEXT};
use crate::error::{Error, Result};
use crate::limits::{MAX_BLOCKS, MAX_DEPTH, MAX_HTML_ELEMENTS, MAX_TABLE_CELLS};
use crate::media::{Pictures, Resolve};
use crate::model::{
    Align, Block, Cell, Document, Inline, Media, MediaId, Meta, NumStyle, Ordered, Style, Table,
};

/// Reads an HTML page and appends its blocks and pictures to `doc`. `resolve`
/// maps a picture source that is not a `data:` URI to its MIME type and
/// bytes. The title, the author and the language fill the document's meta
/// where it has none yet.
pub fn read_html(text: &str, resolve: Resolve<'_>, doc: &mut Document) -> Result<()> {
    read_html_with(text, resolve, doc, &|| false)
}

/// [`read_html`] with a cancel check.
pub fn read_html_with(
    text: &str,
    resolve: Resolve<'_>,
    doc: &mut Document,
    cancel: &dyn Fn() -> bool,
) -> Result<()> {
    read_html_hooked(text, resolve, doc, cancel, None)
}

/// What a reader of a book in many files gives the HTML reader for the links
/// that leave the page.
pub(crate) struct Hooks<'a> {
    /// Maps a link target that is not an in-page anchor to the inner HTML of
    /// the note that it names, when it names one.
    /// The result is `Some(None)` for a note that an earlier link of the book
    /// already took.
    pub(crate) note: &'a dyn Fn(&str) -> Option<Option<std::rc::Rc<str>>>,
    /// Whether the element with this `id` is a note that was taken from this
    /// page, so that it is left out of the page's own text.
    pub(crate) is_note: &'a dyn Fn(&str) -> bool,
    /// Maps a link target that is not an in-page anchor to an in-page anchor
    /// (`#id`), when it names a place in the same book.
    pub(crate) link: &'a dyn Fn(&str) -> Option<String>,
}

/// [`read_html_with`] with the hooks of a book in many files.
pub(crate) fn read_html_hooked(
    text: &str,
    resolve: Resolve<'_>,
    doc: &mut Document,
    cancel: &dyn Fn() -> bool,
    hooks: Option<&Hooks<'_>>,
) -> Result<()> {
    let text = limit_depth(text, MAX_HTML_ELEMENTS)?;
    let html = Html::parse_document(&text);
    let mut pictures = Pictures::new(resolve);
    let mut cx = Cx {
        pictures: &mut pictures,
        media: &mut doc.media,
        note_ids: HashMap::new(),
        note_boxes: HashSet::new(),
        hooks,
        outside_notes: HashMap::new(),
        cancel,
        ticks: 0,
        blocks: 0,
        cells: 0,
    };
    prescan(&html, &mut cx, &mut doc.meta)?;
    let mut blocks = build(html.tree.root(), &mut cx)?;

    let mut used: HashSet<String> = HashSet::new();
    let mut failure: Option<Error> = None;
    resolve_notes(&mut blocks, &mut |label| {
        if failure.is_some() || !used.insert(label.to_string()) {
            return None;
        }
        let built = match cx.note_ids.get(label).copied() {
            Some(id) => build(html.tree.get(id)?, &mut cx),
            None => {
                let inner = cx.outside_notes.get(label)?.clone();
                let fragment = Html::parse_fragment(&limit_depth(&inner, MAX_HTML_ELEMENTS).ok()?);
                build(fragment.tree.root(), &mut cx)
            }
        };
        match built {
            Ok(note) => Some(note),
            Err(e) => {
                failure = Some(e);
                None
            }
        }
    });
    if let Some(e) = failure {
        return Err(e);
    }
    doc.blocks.extend(blocks);
    Ok(())
}

/// Reads a piece of HTML that sits inside a Markdown file.
pub(crate) fn html_blocks(
    raw: &str,
    media: &mut Media,
    pictures: &mut Pictures<'_>,
) -> Result<Vec<Block>> {
    let raw = limit_depth(raw, MAX_HTML_ELEMENTS)?;
    let html = Html::parse_fragment(&raw);
    let mut cx = Cx {
        pictures,
        media,
        note_ids: HashMap::new(),
        note_boxes: HashSet::new(),
        hooks: None,
        outside_notes: HashMap::new(),
        cancel: &|| false,
        ticks: 0,
        blocks: 0,
        cells: 0,
    };
    build(html.tree.root(), &mut cx)
}

/// Elements may nest this deep in the source. html5ever looks down its stack
/// of open elements for every tag it opens, so a page of a hundred thousand
/// nested elements would take minutes. Tags that open past this depth are left
/// out together with their closing tags, and the text inside them stays in
/// the element around them.
const MAX_SOURCE_DEPTH: usize = MAX_DEPTH + 8;

const VOID_TAGS: [&str; 15] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr", "basefont",
];

const RAW_TEXT_TAGS: [&str; 8] = [
    "script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes",
];

/// Whether opening `new` ends the open element `top` by itself (a `<li>` ends
/// the `<li>` before it, and so on).
fn ends_open(top: &str, new: &str) -> bool {
    let is = |names: &[&str]| names.iter().any(|n| new.eq_ignore_ascii_case(n));
    match top.to_ascii_lowercase().as_str() {
        "p" => is(&[
            "p",
            "div",
            "ul",
            "ol",
            "dl",
            "table",
            "blockquote",
            "pre",
            "h1",
            "h2",
            "h3",
            "h4",
            "h5",
            "h6",
            "li",
            "dt",
            "dd",
            "tr",
            "td",
            "th",
            "section",
            "article",
            "header",
            "footer",
            "form",
            "hr",
            "address",
            "fieldset",
            "figure",
            "main",
            "nav",
            "aside",
        ]),
        "li" => is(&["li"]),
        "dt" | "dd" => is(&["dt", "dd"]),
        "td" | "th" => is(&["td", "th", "tr", "tbody", "thead", "tfoot"]),
        "tr" => is(&["tr", "tbody", "thead", "tfoot"]),
        "thead" | "tbody" | "tfoot" => is(&["tbody", "thead", "tfoot"]),
        "option" => is(&["option", "optgroup"]),
        _ => false,
    }
}

/// Leaves out the tags that open deeper than [`MAX_SOURCE_DEPTH`]. A source
/// with more than `max_elements` start tags is refused here, before
/// html5ever builds a tree for it.
pub(crate) fn limit_depth(text: &str, max_elements: usize) -> Result<std::borrow::Cow<'_, str>> {
    use std::borrow::Cow;
    let bytes = text.as_bytes();
    let mut stack: Vec<(&str, bool)> = Vec::new();
    let mut out: Option<String> = None;
    let mut copied = 0usize;
    let mut elements = 0usize;
    // Formatting tags that are open and not yet closed by their own end tag.
    // A block's end tag closes them in the stack above but not in html5ever,
    // which opens them again, so they are counted apart from the stack.
    let mut formatting = 0usize;
    // Whether an `<a>` is open among them: a new one closes it, so it adds
    // nothing to the count.
    let mut anchor_open = false;
    // html5ever marks its list of open formatting elements where a cell or a
    // caption starts, and drops what was added since at its end tag. Each
    // entry here is the count and the anchor flag at such a start.
    let mut marks: Vec<(usize, bool)> = Vec::new();
    let mut i = 0usize;
    while let Some(off) = text[i..].find('<') {
        let start = i + off;
        let rest = &text[start..];
        if rest.starts_with("<!--") {
            i = rest.find("-->").map_or(text.len(), |e| start + e + 3);
            continue;
        }
        let next = rest.as_bytes().get(1).copied().unwrap_or(0);
        if next == b'!' || next == b'?' {
            i = rest.find('>').map_or(text.len(), |e| start + e + 1);
            continue;
        }
        let closing = next == b'/';
        let name_start = start + 1 + usize::from(closing);
        let name_len = bytes
            .get(name_start..)
            .unwrap_or(&[])
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-' || **b == b':')
            .count();
        if name_len == 0 || !bytes[name_start].is_ascii_alphabetic() {
            i = start + 1;
            continue;
        }
        let name = &text[name_start..name_start + name_len];
        // Find the end of the tag, skipping quoted attribute values.
        let mut end = text.len();
        let mut quote: Option<u8> = None;
        let mut prev = 0u8;
        for (k, &b) in bytes.iter().enumerate().skip(name_start + name_len) {
            match quote {
                Some(q) => {
                    if b == q {
                        quote = None;
                    }
                }
                None => {
                    if (b == b'"' || b == 0x27) && prev == b'=' {
                        quote = Some(b);
                    } else if b == b'>' {
                        end = k + 1;
                        break;
                    }
                }
            }
            if !b.is_ascii_whitespace() {
                prev = b;
            }
        }
        i = end;
        let drop_tag = if closing {
            let drop_close = match stack
                .iter()
                .rev()
                .take(1024)
                .position(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|p| stack.len() - 1 - p)
            {
                Some(j) => {
                    let dropped = stack[j].1;
                    stack.truncate(j);
                    dropped
                }
                None => false,
            };
            if is_cell(name) {
                if let Some((count, open)) = marks.pop() {
                    formatting = count;
                    anchor_open = open;
                }
            } else if name.eq_ignore_ascii_case("a") {
                if anchor_open {
                    formatting = formatting.saturating_sub(1);
                    anchor_open = false;
                }
            } else if is_formatting(name) {
                formatting = formatting.saturating_sub(1);
            }
            drop_close
        } else {
            elements += 1;
            if elements > max_elements {
                return Err(Error::TooLarge("it holds too many HTML elements"));
            }
            let self_closing = end >= 2 && bytes[end - 2] == b'/';
            let void = self_closing || VOID_TAGS.iter().any(|v| v.eq_ignore_ascii_case(name));
            if void {
                false
            } else {
                while stack.last().is_some_and(|(top, _)| ends_open(top, name)) {
                    stack.pop();
                }
                // A new anchor closes the open one, and what is inside it.
                if anchor_open && name.eq_ignore_ascii_case("a") {
                    if let Some(j) = stack
                        .iter()
                        .rev()
                        .take(1024)
                        .position(|(n, _)| n.eq_ignore_ascii_case("a"))
                        .map(|p| stack.len() - 1 - p)
                    {
                        stack.truncate(j);
                    }
                    formatting = formatting.saturating_sub(1);
                    anchor_open = false;
                }
                let mut too_deep = stack.len() >= MAX_SOURCE_DEPTH;
                if is_cell(name) {
                    if marks.len() < MAX_SOURCE_DEPTH {
                        marks.push((formatting, anchor_open));
                    }
                } else if is_formatting(name) {
                    too_deep |= formatting >= MAX_SOURCE_DEPTH;
                    if !too_deep {
                        formatting += 1;
                        anchor_open |= name.eq_ignore_ascii_case("a");
                    }
                }
                stack.push((name, too_deep));
                if RAW_TEXT_TAGS.iter().any(|r| r.eq_ignore_ascii_case(name)) {
                    // The text up to the closing tag is not markup.
                    i = find_close(&bytes[end..], name).map_or(text.len(), |e| end + e);
                }
                too_deep
            }
        };
        if drop_tag {
            let buf = out.get_or_insert_with(|| String::with_capacity(text.len()));
            buf.push_str(&text[copied..start]);
            copied = end;
        }
    }
    Ok(match out {
        Some(mut buf) => {
            buf.push_str(&text[copied..]);
            Cow::Owned(buf)
        }
        None => Cow::Borrowed(text),
    })
}

/// Whether `name` is a tag after which html5ever forgets the formatting
/// elements that were opened inside it.
fn is_cell(name: &str) -> bool {
    ["td", "th", "caption"]
        .iter()
        .any(|c| c.eq_ignore_ascii_case(name))
}

/// Whether `name` is a tag that html5ever re-opens after a misnested end tag.
fn is_formatting(name: &str) -> bool {
    const FORMATTING: [&str; 14] = [
        "a", "b", "big", "code", "em", "font", "i", "nobr", "s", "small", "strike", "strong", "tt",
        "u",
    ];
    FORMATTING.iter().any(|f| f.eq_ignore_ascii_case(name))
}

/// The offset of the first closing tag for `name` in `hay`, ignoring case.
fn find_close(hay: &[u8], name: &str) -> Option<usize> {
    let n = name.as_bytes();
    let mut j = 0;
    while j + 2 + n.len() <= hay.len() {
        if hay[j] == b'<'
            && hay[j + 1] == b'/'
            && hay[j + 2..j + 2 + n.len()].eq_ignore_ascii_case(n)
        {
            return Some(j);
        }
        j += 1;
    }
    None
}

/// Decodes the bytes of an HTML file: a byte order mark first, then the
/// charset that the page's own `<meta>` names, then UTF-8, then Windows-1252.
pub fn decode_html(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF])
        || bytes.starts_with(&[0xFF, 0xFE])
        || bytes.starts_with(&[0xFE, 0xFF])
    {
        return crate::text::decode(bytes);
    }
    if let Some(label) = meta_charset(&bytes[..bytes.len().min(4096)]) {
        if let Some(enc) = encoding_rs::Encoding::for_label(label.as_bytes()) {
            return enc.decode_without_bom_handling(bytes).0.into_owned();
        }
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => crate::text::decode_with_codepage(bytes, 1252),
    }
}

fn meta_charset(head: &[u8]) -> Option<String> {
    let lower: String = head
        .iter()
        .map(|&b| b.to_ascii_lowercase() as char)
        .collect();
    let at = lower.find("charset")?;
    let rest = lower[at + 7..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let rest = rest.trim_start_matches(['"', '\'']);
    let label: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
        .collect();
    (!label.is_empty()).then_some(label)
}

/// What the walk shares between a page and the notes inside it.
struct Cx<'m, 'r> {
    pictures: &'m mut Pictures<'r>,
    media: &'m mut Media,
    /// Footnote `id`s mapped to their list item.
    note_ids: HashMap<String, NodeId>,
    /// The elements that hold the notes; the main walk skips them.
    note_boxes: HashSet<NodeId>,
    hooks: Option<&'m Hooks<'m>>,
    /// Notes that hooks found in other files, by the link target.
    outside_notes: HashMap<String, std::rc::Rc<str>>,
    cancel: &'m dyn Fn() -> bool,
    ticks: usize,
    /// Blocks and table cells built so far, for the early stop.
    blocks: usize,
    cells: usize,
}

impl Cx<'_, '_> {
    fn tick(&mut self) -> Result<()> {
        self.ticks += 1;
        if self.blocks > MAX_BLOCKS {
            return Err(Error::TooLarge("it holds too many blocks"));
        }
        if self.cells > MAX_TABLE_CELLS {
            return Err(Error::TooLarge("it holds too many table cells"));
        }
        if self.ticks % 4096 == 0 && (self.cancel)() {
            return Err(Error::Cancelled);
        }
        Ok(())
    }
}

/// Finds the title, author and language, and the notes section.
fn prescan(html: &Html, cx: &mut Cx<'_, '_>, meta: &mut Meta) -> Result<()> {
    let mut inside_box = false;
    let mut authors: Vec<String> = Vec::new();
    for edge in html.tree.root().traverse() {
        cx.tick()?;
        match edge {
            Edge::Open(node) => {
                let Some(el) = node.value().as_element() else {
                    continue;
                };
                match el.name() {
                    "title" if meta.title.is_none() => {
                        let text: String = node
                            .descendants()
                            .filter_map(|d| d.value().as_text().map(|t| t.to_string()))
                            .collect();
                        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                        if !text.is_empty() {
                            meta.title = Some(text);
                        }
                    }
                    "meta"
                        if el
                            .attr("name")
                            .is_some_and(|n| n.eq_ignore_ascii_case("author")) =>
                    {
                        if let Some(a) = el.attr("content").map(str::trim).filter(|a| !a.is_empty())
                        {
                            authors.push(a.to_string());
                        }
                    }
                    "html" if meta.language.is_none() => {
                        meta.language = el
                            .attr("lang")
                            .or_else(|| el.attr("xml:lang"))
                            .map(str::trim)
                            .filter(|l| !l.is_empty())
                            .map(str::to_string);
                    }
                    _ => {}
                }
                if !inside_box && is_notes_box(el) {
                    inside_box = true;
                    cx.note_boxes.insert(node.id());
                    for d in node.descendants() {
                        if let Some(li) = d.value().as_element() {
                            if li.name() == "li" {
                                if let Some(id) = li.attr("id") {
                                    cx.note_ids.insert(id.to_string(), d.id());
                                }
                            }
                        }
                    }
                }
            }
            Edge::Close(node) => {
                if cx.note_boxes.contains(&node.id()) {
                    inside_box = false;
                }
            }
        }
    }
    if meta.authors.is_empty() {
        meta.authors = authors;
    }
    Ok(())
}

fn is_notes_box(el: &Element) -> bool {
    matches!(el.name(), "section" | "div" | "aside" | "footer")
        && (el.classes().any(|c| c == "footnotes" || c == "endnotes")
            || el.attr("role") == Some("doc-endnotes"))
}

struct Frame {
    id: NodeId,
    kind: Kind,
    saved: Vec<Block>,
}

enum Kind {
    Quote,
    List {
        ordered: Option<Ordered>,
        items: Vec<Vec<Block>>,
    },
    Item,
    Table(TableAcc),
    Cell {
        col_span: u32,
        row_span: u32,
        align: Align,
        th: bool,
    },
    Caption,
}

struct TableAcc {
    table: Table,
    row: Vec<Cell>,
    in_head: bool,
    in_row: bool,
    row_all_th: bool,
}

struct LinkState {
    id: NodeId,
    href: String,
    buf: Vec<Inline>,
}

struct Walk<'c, 'm, 'r> {
    cx: &'c mut Cx<'m, 'r>,
    blocks: Vec<Block>,
    frames: Vec<Frame>,
    inl: Vec<Inline>,
    link: Option<LinkState>,
    style: Style,
    style_stack: Vec<Style>,
    last_space: bool,
    skip: Option<NodeId>,
}

/// The mark for a reference to the note `label`, with the first of the text
/// that the link at `node` shows.
fn note_mark(label: &str, node: NodeRef<'_, Node>) -> String {
    let shown: String = node
        .descendants()
        .filter_map(|n| n.value().as_text())
        .flat_map(|t| t.chars())
        .filter(|c| !c.is_control())
        .take(24)
        .collect();
    let shown = shown.trim().trim_matches(['[', ']']).trim();
    format!("{NOTE_MARK}{label}{NOTE_TEXT}{shown}")
}

/// Turns the subtree under `root` into blocks.
fn build(root: NodeRef<'_, Node>, cx: &mut Cx<'_, '_>) -> Result<Vec<Block>> {
    let root_id = root.id();
    let mut w = Walk {
        cx,
        blocks: Vec::new(),
        frames: Vec::new(),
        inl: Vec::new(),
        link: None,
        style: Style::empty(),
        style_stack: Vec::new(),
        last_space: true,
        skip: None,
    };
    for edge in root.traverse() {
        w.cx.tick()?;
        match edge {
            Edge::Open(node) => {
                if w.skip.is_some() {
                    continue;
                }
                if w.cx.note_boxes.contains(&node.id()) {
                    w.skip = Some(node.id());
                    continue;
                }
                if let (Some(hooks), Some(id)) = (
                    w.cx.hooks,
                    node.value().as_element().and_then(|e| e.attr("id")),
                ) {
                    // A note that is being built is not left out for being a
                    // note that a link took: its own text is what is wanted.
                    if node.id() != root_id && (hooks.is_note)(id) {
                        w.skip = Some(node.id());
                        continue;
                    }
                }
                match node.value() {
                    Node::Text(t) => w.text(t),
                    Node::Element(el) => w.open(node, el),
                    _ => {}
                }
            }
            Edge::Close(node) => {
                if let Some(s) = w.skip {
                    if s == node.id() {
                        w.skip = None;
                    }
                    continue;
                }
                if let Node::Element(el) = node.value() {
                    w.close(node, el);
                }
            }
        }
    }
    w.flush();
    while let Some(frame) = w.frames.pop() {
        // A frame left open by a cancelled or damaged walk: keep its text.
        let inner = std::mem::take(&mut w.blocks);
        w.blocks = frame.saved;
        w.blocks.extend(inner);
    }
    Ok(w.blocks)
}

fn is_dropped(name: &str) -> bool {
    matches!(
        name,
        "script"
            | "style"
            | "template"
            | "iframe"
            | "object"
            | "embed"
            | "applet"
            | "head"
            | "title"
            | "meta"
            | "link"
            | "base"
            | "nav"
            | "svg"
            | "math"
            | "input"
            | "button"
            | "select"
            | "textarea"
            | "option"
            | "optgroup"
            | "datalist"
            | "frame"
            | "frameset"
    )
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "body"
            | "center"
            | "dd"
            | "details"
            | "dialog"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "header"
            | "hgroup"
            | "html"
            | "legend"
            | "main"
            | "section"
            | "summary"
    )
}

fn style_of(el: &Element) -> Style {
    match el.name() {
        "b" | "strong" => Style::BOLD,
        "i" | "em" | "cite" | "var" | "dfn" => Style::ITALIC,
        "u" | "ins" => Style::UNDERLINE,
        "s" | "strike" | "del" => Style::STRIKE,
        "sup" => Style::SUP,
        "sub" => Style::SUB,
        "code" | "kbd" | "samp" | "tt" => Style::CODE,
        "span"
            if el.classes().any(|c| c == "smallcaps")
                || style_has(el, "font-variant:small-caps") =>
        {
            Style::SMALLCAPS
        }
        _ => Style::empty(),
    }
}

/// Whether the element's `style` attribute holds `needle`, ignoring case and
/// white space. `needle` is written in lower case without spaces.
fn style_has(el: &Element, needle: &str) -> bool {
    el.attr("style").is_some_and(|s| {
        let s: String = s
            .chars()
            .filter(|c| !c.is_whitespace())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        s.contains(needle)
    })
}

fn break_before(el: &Element) -> bool {
    style_has(el, "break-before:page")
        || style_has(el, "break-before:always")
        || style_has(el, "page-break-before:always")
}

fn break_after(el: &Element) -> bool {
    style_has(el, "break-after:page")
        || style_has(el, "break-after:always")
        || style_has(el, "page-break-after:always")
}

fn align_of(el: &Element) -> Align {
    let from_style = ["center", "right", "justify", "left"]
        .into_iter()
        .find(|a| style_has(el, &format!("text-align:{a}")));
    let word = from_style
        .map(str::to_string)
        .or_else(|| el.attr("align").map(|a| a.trim().to_ascii_lowercase()));
    match word.as_deref() {
        Some("center") => Align::Center,
        Some("right") => Align::Right,
        Some("justify") => Align::Justify,
        _ => Align::Left,
    }
}

fn span_attr(el: &Element, name: &str) -> u32 {
    el.attr(name)
        .and_then(|v| v.trim().parse::<u32>().ok())
        .map_or(1, |n| n.clamp(1, 1000))
}

fn px_to_pt(v: Option<&str>) -> Option<f32> {
    let v = v?.trim().trim_end_matches("px").trim();
    let n: f32 = v.parse().ok()?;
    (n > 0.0 && n < 100_000.0).then_some(n * 0.75)
}

impl Walk<'_, '_, '_> {
    fn add(&mut self, block: Block) {
        self.cx.blocks += 1;
        self.blocks.push(block);
    }

    fn emit(&mut self, inline: Inline) {
        match &mut self.link {
            Some(l) => l.buf.push(inline),
            None => self.inl.push(inline),
        }
    }

    fn text(&mut self, t: &str) {
        let mut s = String::with_capacity(t.len());
        for c in t.chars() {
            if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c') {
                if !self.last_space {
                    s.push(' ');
                    self.last_space = true;
                }
            } else {
                s.push(c);
                self.last_space = false;
            }
        }
        if !s.is_empty() {
            let style = self.style;
            self.emit(Inline::Text { text: s, style });
        }
    }

    /// Ends the piece of a link that sits in the current paragraph. The link
    /// stays open, and its text goes on in the next paragraph.
    fn close_link_piece(&mut self) {
        if let Some(l) = &mut self.link {
            if !l.buf.is_empty() {
                let content = std::mem::take(&mut l.buf);
                self.inl.push(Inline::Link {
                    href: l.href.clone(),
                    content,
                });
            }
        }
    }

    /// Takes the inlines gathered so far, without their trailing space.
    fn take_inlines(&mut self) -> Vec<Inline> {
        self.close_link_piece();
        let mut inl = std::mem::take(&mut self.inl);
        trim_end(&mut inl);
        self.last_space = true;
        inl
    }

    fn flush_with(&mut self, align: Align) {
        let content = self.take_inlines();
        if !content.is_empty() {
            self.add(Block::Paragraph { content, align });
        }
    }

    fn flush(&mut self) {
        self.flush_with(Align::Left);
    }

    fn can_nest(&self) -> bool {
        self.frames.len() < MAX_DEPTH
    }

    fn push_frame(&mut self, id: NodeId, kind: Kind) {
        self.flush();
        let saved = std::mem::take(&mut self.blocks);
        self.frames.push(Frame { id, kind, saved });
    }

    fn top_is(&self, id: NodeId) -> bool {
        self.frames.last().is_some_and(|f| f.id == id)
    }

    fn open(&mut self, node: NodeRef<'_, Node>, el: &Element) {
        let name = el.name();
        if is_dropped(name) {
            self.skip = Some(node.id());
            return;
        }
        match name {
            "br" => {
                self.emit(Inline::Break);
                self.last_space = true;
            }
            "hr" => {
                self.flush();
                self.add(Block::Rule);
            }
            "img" => self.image(el),
            "a" => self.open_a(node, el),
            "pre" => {
                self.pre(node);
                self.skip = Some(node.id());
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" => {
                self.flush();
                if break_before(el) {
                    self.add(Block::PageBreak);
                }
            }
            "blockquote" if self.can_nest() => self.push_frame(node.id(), Kind::Quote),
            "ul" | "ol" | "menu" | "dir" if self.can_nest() => {
                let ordered = (name == "ol").then(|| Ordered {
                    start: el
                        .attr("start")
                        .and_then(|v| v.trim().parse::<i64>().ok())
                        .map_or(1, |n| n.clamp(0, i64::from(u32::MAX)) as u32),
                    style: match el.attr("type") {
                        Some("a") => NumStyle::LowerAlpha,
                        Some("A") => NumStyle::UpperAlpha,
                        Some("i") => NumStyle::LowerRoman,
                        Some("I") => NumStyle::UpperRoman,
                        _ => NumStyle::Decimal,
                    },
                });
                self.push_frame(
                    node.id(),
                    Kind::List {
                        ordered,
                        items: Vec::new(),
                    },
                );
            }
            "li" => {
                if matches!(
                    self.frames.last(),
                    Some(Frame {
                        kind: Kind::List { .. },
                        ..
                    })
                ) && self.can_nest()
                {
                    self.push_frame(node.id(), Kind::Item);
                } else {
                    self.flush();
                }
            }
            "table" if self.can_nest() => self.push_frame(
                node.id(),
                Kind::Table(TableAcc {
                    table: Table::default(),
                    row: Vec::new(),
                    in_head: false,
                    in_row: false,
                    row_all_th: true,
                }),
            ),
            "caption" => {
                if self.top_table().is_some() {
                    self.push_frame(node.id(), Kind::Caption);
                }
            }
            "thead" | "tbody" | "tfoot" => {
                if let Some(t) = self.top_table() {
                    t.in_head = name == "thead";
                }
            }
            "tr" => {
                if self.top_table().is_some() {
                    if let Some(t) = self.top_table() {
                        t.row = Vec::new();
                        t.in_row = true;
                        t.row_all_th = true;
                    }
                }
            }
            "td" | "th" => {
                if self.top_table().is_some_and(|t| t.in_row) {
                    self.push_frame(
                        node.id(),
                        Kind::Cell {
                            col_span: span_attr(el, "colspan"),
                            row_span: span_attr(el, "rowspan"),
                            align: align_of(el),
                            th: name == "th",
                        },
                    );
                } else if self.top_table().is_some() {
                    // A cell with no row around it: start the row.
                    if let Some(t) = self.top_table() {
                        t.in_row = true;
                        t.row = Vec::new();
                        t.row_all_th = true;
                    }
                    self.push_frame(
                        node.id(),
                        Kind::Cell {
                            col_span: span_attr(el, "colspan"),
                            row_span: span_attr(el, "rowspan"),
                            align: align_of(el),
                            th: name == "th",
                        },
                    );
                }
            }
            _ if is_block(name) => {
                self.flush();
                if break_before(el) {
                    self.add(Block::PageBreak);
                }
            }
            _ => {}
        }
        let s = style_of(el);
        if !s.is_empty() {
            self.style_stack.push(self.style);
            self.style |= s;
        }
    }

    fn top_table(&mut self) -> Option<&mut TableAcc> {
        match self.frames.last_mut() {
            Some(Frame {
                kind: Kind::Table(t),
                ..
            }) => Some(t),
            _ => None,
        }
    }

    fn close(&mut self, node: NodeRef<'_, Node>, el: &Element) {
        let name = el.name();
        let id = node.id();
        match name {
            "a" => {
                if self.link.as_ref().is_some_and(|l| l.id == id) {
                    self.close_link_piece();
                    self.link = None;
                }
            }
            "p" => {
                self.flush_with(align_of(el));
                if break_after(el) {
                    self.add(Block::PageBreak);
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = name.as_bytes()[1] - b'0';
                let content = self.take_inlines();
                if !content.is_empty() {
                    self.add(Block::Heading {
                        level,
                        content,
                        id: el.attr("id").filter(|i| !i.is_empty()).map(str::to_string),
                    });
                }
                if break_after(el) {
                    self.add(Block::PageBreak);
                }
            }
            "blockquote" | "ul" | "ol" | "menu" | "dir" | "li" | "table" | "caption" | "td"
            | "th" => self.close_frame(id),
            "thead" | "tbody" | "tfoot" => {
                if let Some(t) = self.top_table() {
                    t.in_head = false;
                }
            }
            "tr" => self.end_row(),
            _ if is_block(name) => {
                self.flush();
                if break_after(el) {
                    self.add(Block::PageBreak);
                }
            }
            _ => {}
        }
        if !style_of(el).is_empty() {
            if let Some(s) = self.style_stack.pop() {
                self.style = s;
            }
        }
    }

    fn end_row(&mut self) {
        if let Some(t) = self.top_table() {
            if !t.in_row {
                return;
            }
            t.in_row = false;
            let row = std::mem::take(&mut t.row);
            if row.is_empty() {
                return;
            }
            let leading = t.table.head_rows == t.table.rows.len();
            t.table.rows.push(row);
            if t.in_head || (leading && t.row_all_th) {
                t.table.head_rows = t.table.rows.len();
            }
        }
    }

    fn close_frame(&mut self, id: NodeId) {
        if !self.top_is(id) {
            return;
        }
        self.flush();
        let Some(frame) = self.frames.pop() else {
            return;
        };
        let inner = std::mem::replace(&mut self.blocks, frame.saved);
        match frame.kind {
            Kind::Quote => self.add(Block::Quote(inner)),
            Kind::List { ordered, items } => {
                self.blocks.extend(inner);
                self.add(Block::List { ordered, items });
            }
            Kind::Item => {
                if let Some(Frame {
                    kind: Kind::List { items, .. },
                    ..
                }) = self.frames.last_mut()
                {
                    items.push(inner);
                }
            }
            Kind::Table(t) => {
                self.blocks.extend(inner);
                self.add(Block::Table(t.table));
            }
            Kind::Cell {
                col_span,
                row_span,
                align,
                th,
            } => {
                self.cx.cells += 1;
                if let Some(t) = self.top_table() {
                    t.row.push(Cell {
                        blocks: inner,
                        col_span,
                        row_span,
                        align,
                    });
                    t.row_all_th &= th;
                }
            }
            Kind::Caption => {
                let mut caption: Vec<Inline> = Vec::new();
                for block in inner {
                    if let Block::Paragraph { content, .. } | Block::Heading { content, .. } = block
                    {
                        if !caption.is_empty() {
                            caption.push(Inline::Text {
                                text: " ".to_string(),
                                style: Style::empty(),
                            });
                        }
                        caption.extend(content);
                    }
                }
                if let Some(t) = self.top_table() {
                    t.table.caption = caption;
                }
            }
        }
    }

    fn image(&mut self, el: &Element) {
        let alt = el.attr("alt").unwrap_or("").trim().to_string();
        let src = el.attr("src").unwrap_or("").trim();
        let id = if src.is_empty() {
            None
        } else {
            self.cx.pictures.get(self.cx.media, src)
        };
        self.place_picture(
            id,
            alt,
            px_to_pt(el.attr("width")),
            px_to_pt(el.attr("height")),
        );
    }

    fn place_picture(
        &mut self,
        id: Option<MediaId>,
        alt: String,
        width_pt: Option<f32>,
        height_pt: Option<f32>,
    ) {
        match id {
            Some(media) => {
                self.emit(Inline::Image {
                    media,
                    alt,
                    width_pt,
                    height_pt,
                });
                self.last_space = false;
            }
            None if !alt.is_empty() => {
                let style = self.style;
                self.emit(Inline::Text { text: alt, style });
                self.last_space = false;
            }
            None => {}
        }
    }

    fn open_a(&mut self, node: NodeRef<'_, Node>, el: &Element) {
        let href = el.attr("href");
        if let Some(h) = href {
            let h = h.trim();
            let is_back = el.classes().any(|c| c == "fnback" || c == "footnote-back")
                || h.starts_with("#fnref")
                || el.attr("role") == Some("doc-backlink")
                || el.attr("epub:type").is_some_and(|t| t.contains("backlink"));
            if is_back {
                self.skip = Some(node.id());
                return;
            }
            if let Some(target) = h.strip_prefix('#') {
                if self.cx.note_ids.contains_key(target) {
                    self.emit(Inline::Anchor(note_mark(target, node)));
                    self.last_space = false;
                    self.skip = Some(node.id());
                    return;
                }
            }
            let mut h = h.to_string();
            if !h.starts_with('#') {
                if let Some(hooks) = self.cx.hooks {
                    if let Some(found) = (hooks.note)(&h) {
                        self.emit(Inline::Anchor(note_mark(&h, node)));
                        self.last_space = false;
                        if let Some(inner) = found {
                            self.cx.outside_notes.insert(h, inner);
                        }
                        self.skip = Some(node.id());
                        return;
                    }
                    if let Some(anchor) = (hooks.link)(&h) {
                        h = anchor;
                    }
                }
            }
            if self.link.is_none() {
                if let Some(href) = clean_href(&h) {
                    self.link = Some(LinkState {
                        id: node.id(),
                        href,
                        buf: Vec::new(),
                    });
                }
            }
        } else if let Some(name) = el.attr("id").or_else(|| el.attr("name")) {
            if !name.is_empty() {
                self.emit(Inline::Anchor(name.to_string()));
            }
        }
    }

    /// A `pre` element becomes one code block.
    fn pre(&mut self, node: NodeRef<'_, Node>) {
        self.flush();
        let mut text = String::new();
        let mut lang: Option<String> = None;
        for d in node.descendants() {
            match d.value() {
                Node::Text(t) => text.push_str(t),
                Node::Element(el) => {
                    if el.name() == "br" {
                        text.push('\n');
                    }
                    if lang.is_none() {
                        lang = el.classes().find_map(|c| {
                            c.strip_prefix("language-")
                                .or_else(|| c.strip_prefix("lang-"))
                                .filter(|l| !l.is_empty())
                                .map(str::to_string)
                        });
                    }
                }
                _ => {}
            }
        }
        if text.ends_with('\n') {
            text.pop();
        }
        self.add(Block::Code { text, lang });
    }
}

/// Removes the trailing space and line breaks from a run of inlines.
fn trim_end(inl: &mut Vec<Inline>) {
    while let Some(last) = inl.last_mut() {
        match last {
            Inline::Text { text, .. } => {
                let trimmed = text.trim_end_matches(' ').len();
                text.truncate(trimmed);
                if text.is_empty() {
                    inl.pop();
                } else {
                    break;
                }
            }
            Inline::Break => {
                inl.pop();
            }
            Inline::Link { content, .. } => {
                trim_end(content);
                if content.is_empty() {
                    inl.pop();
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
}

/// A raw HTML tag inside a Markdown paragraph.
pub(crate) enum InlineTag {
    Break,
    Style {
        style: Style,
        open: bool,
    },
    Anchor(String),
    Image {
        src: String,
        alt: String,
        width: Option<f32>,
        height: Option<f32>,
    },
    /// A tag that is understood and carries nothing: a comment or a link.
    Ignore,
}

/// Reads one raw tag. Only br, sup, sub, u, img, and anchors with an `id` are
/// understood; any other tag gives `None` and stays text.
pub(crate) fn inline_tag(raw: &str) -> Option<InlineTag> {
    let raw = raw.trim();
    if raw.starts_with("<!--") {
        return Some(InlineTag::Ignore);
    }
    let inner = raw.strip_prefix('<')?.strip_suffix('>')?;
    let inner = inner.strip_suffix('/').unwrap_or(inner);
    let (open, inner) = match inner.strip_prefix('/') {
        Some(rest) => (false, rest),
        None => (true, inner),
    };
    let name_len = inner
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(inner.len());
    let name = inner[..name_len].to_ascii_lowercase();
    let attrs = parse_attrs(&inner[name_len..]);
    let attr = |n: &str| attrs.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    match name.as_str() {
        "br" => Some(InlineTag::Break),
        "u" | "ins" => Some(InlineTag::Style {
            style: Style::UNDERLINE,
            open,
        }),
        "sup" => Some(InlineTag::Style {
            style: Style::SUP,
            open,
        }),
        "sub" => Some(InlineTag::Style {
            style: Style::SUB,
            open,
        }),
        "a" => match (open, attr("href"), attr("id").or_else(|| attr("name"))) {
            (true, None, Some(id)) if !id.is_empty() => Some(InlineTag::Anchor(id)),
            _ => Some(InlineTag::Ignore),
        },
        "img" if open => Some(InlineTag::Image {
            src: attr("src").unwrap_or_default(),
            alt: attr("alt").unwrap_or_default(),
            width: px_to_pt(attr("width").as_deref()),
            height: px_to_pt(attr("height").as_deref()),
        }),
        _ => None,
    }
}

fn parse_attrs(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && (chars[i].is_whitespace() || chars[i] == '/') {
            i += 1;
        }
        let start = i;
        while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '=' && chars[i] != '/' {
            i += 1;
        }
        if start == i {
            break;
        }
        let key: String = chars[start..i]
            .iter()
            .collect::<String>()
            .to_ascii_lowercase();
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < chars.len() && chars[i] == '=' {
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i < chars.len() && (chars[i] == '"' || chars[i] == '\'') {
                let q = chars[i];
                i += 1;
                while i < chars.len() && chars[i] != q {
                    value.push(chars[i]);
                    i += 1;
                }
                i += 1;
            } else {
                while i < chars.len() && !chars[i].is_whitespace() {
                    value.push(chars[i]);
                    i += 1;
                }
            }
        }
        out.push((key, unescape(&value)));
    }
    out
}

fn unescape(v: &str) -> String {
    v.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}
