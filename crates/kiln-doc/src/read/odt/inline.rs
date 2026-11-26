//! The inline content of one paragraph: text, spans, links, pictures and
//! notes. The walk keeps its own stack, so nesting cannot overflow the call
//! stack.

use roxmltree::Node;

use super::super::clean_href;
use super::super::flow::Flow;
use super::body::{Ctx, Reader};
use super::ns::*;
use super::package::package_path;
use super::styles::Family;
use crate::error::Result;
use crate::limits::{MAX_DEPTH, MAX_MEDIA_BYTES};
use crate::media::{admit, base64_decode, extension_for_mime};
use crate::model::{Inline, MediaId, Style};

/// The most spaces that one `text:s` gives. A file may ask for more, but it
/// would be a way to make a small file into a very large paragraph.
const MAX_SPACES: usize = 128;

struct Frame {
    href: Option<String>,
    inlines: Vec<Inline>,
}

/// The state of one paragraph: the open links, and whether the last text
/// ended in a space, which a following space collapses into.
pub(super) struct ParaCtx {
    frames: Vec<Frame>,
    prev_space: bool,
}

impl ParaCtx {
    pub(super) fn new() -> ParaCtx {
        ParaCtx {
            frames: vec![Frame {
                href: None,
                inlines: Vec::new(),
            }],
            // Spaces at the start of a paragraph are ignored.
            prev_space: true,
        }
    }

    fn push(&mut self, inline: Inline) {
        self.prev_space = false;
        if let Some(top) = self.frames.last_mut() {
            top.inlines.push(inline);
        }
    }

    /// Text from the file: every run of white space is one space.
    fn text(&mut self, s: &str, style: Style) {
        let mut out = String::with_capacity(s.len());
        for c in s.chars() {
            if matches!(c, ' ' | '\t' | '\n' | '\r') {
                if !self.prev_space {
                    out.push(' ');
                }
                self.prev_space = true;
            } else {
                out.push(c);
                self.prev_space = false;
            }
        }
        if !out.is_empty() {
            if let Some(top) = self.frames.last_mut() {
                top.inlines.push(Inline::Text { text: out, style });
            }
        }
    }

    /// Text that is kept as it is (`text:s`, `text:tab`).
    fn literal(&mut self, s: &str, style: Style) {
        self.push(Inline::Text {
            text: s.to_string(),
            style,
        });
    }

    fn close_to(&mut self, len: usize) {
        while self.frames.len() > len.max(1) {
            let Some(frame) = self.frames.pop() else {
                break;
            };
            match frame.href {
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

    fn finish(mut self) -> Vec<Inline> {
        self.close_to(1);
        self.frames.pop().map(|f| f.inlines).unwrap_or_default()
    }
}

pub(super) fn is_blank(inlines: &[Inline]) -> bool {
    inlines.iter().all(|i| match i {
        Inline::Text { text, .. } => text.trim().is_empty(),
        Inline::Break | Inline::Anchor(_) => true,
        _ => false,
    })
}

pub(super) fn plain_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    let mut stack: Vec<&Inline> = inlines.iter().rev().collect();
    while let Some(i) = stack.pop() {
        match i {
            Inline::Text { text, .. } => out.push_str(text),
            Inline::Link { content, .. } => stack.extend(content.iter().rev()),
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
    let mut stack: Vec<&Inline> = inlines.iter().rev().collect();
    while let Some(i) = stack.pop() {
        match i {
            Inline::Text { text, .. } => out.push_str(text),
            Inline::Link { content, .. } => stack.extend(content.iter().rev()),
            Inline::Break => out.push('\n'),
            _ => {}
        }
    }
    out
}

enum Step<'a, 'i> {
    Node(Node<'a, 'i>, Style),
    Exit(usize),
}

impl<'r, 'z> Reader<'r, 'z> {
    /// Reads the content of a paragraph or heading, starting from the style
    /// `base`.
    pub(super) fn inlines<'a, 'i>(
        &mut self,
        root: Node<'a, 'i>,
        base: Style,
        ctx: Ctx<'a>,
    ) -> Result<Vec<Inline>> {
        let mut pc = ParaCtx::new();
        let mut stack: Vec<Step<'a, 'i>> =
            root.children().rev().map(|c| Step::Node(c, base)).collect();
        while let Some(step) = stack.pop() {
            self.tick()?;
            let (n, style) = match step {
                Step::Exit(len) => {
                    pc.close_to(len);
                    continue;
                }
                Step::Node(n, style) => (n, style),
            };
            if n.is_text() {
                pc.text(n.text().unwrap_or(""), style);
                continue;
            }
            if !n.is_element() {
                continue;
            }
            let name = n.tag_name().name();
            match n.tag_name().namespace() {
                Some(TEXT) => match name {
                    "span" => {
                        let mut inner = style;
                        if let Some(s) = attr(n, TEXT, "style-name") {
                            self.styles.resolve(Family::Text, s).text.apply(&mut inner);
                        }
                        stack.extend(n.children().rev().map(|c| Step::Node(c, inner)));
                    }
                    "a" => self.open_link(n, style, &mut pc, &mut stack),
                    "s" => {
                        let count = attr(n, TEXT, "c")
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(1)
                            .clamp(1, MAX_SPACES);
                        pc.literal(&" ".repeat(count), style);
                    }
                    "tab" => pc.literal("\t", style),
                    "line-break" => pc.push(Inline::Break),
                    "bookmark" | "bookmark-start" => {
                        if let Some(name) = attr(n, TEXT, "name").filter(|a| *a != "_GoBack") {
                            pc.push(Inline::Anchor(name.to_string()));
                        }
                    }
                    "note" => {
                        if let Some(blocks) = self.note(n, ctx)? {
                            pc.push(Inline::Note(blocks));
                        }
                    }
                    "bookmark-end" | "soft-page-break" | "note-citation" | "note-body"
                    | "ruby-text" | "tracked-changes" => {}
                    // Fields, ruby and the like hold their text as children.
                    _ => stack.extend(n.children().rev().map(|c| Step::Node(c, style))),
                },
                Some(DRAW) => match name {
                    "frame" => self.frame(n, &mut pc, ctx)?,
                    "a" => self.open_link(n, style, &mut pc, &mut stack),
                    _ => {}
                },
                _ => {}
            }
        }
        Ok(pc.finish())
    }

    fn open_link<'a, 'i>(
        &mut self,
        n: Node<'a, 'i>,
        style: Style,
        pc: &mut ParaCtx,
        stack: &mut Vec<Step<'a, 'i>>,
    ) {
        let before = pc.frames.len();
        if before <= MAX_DEPTH {
            if let Some(href) = attr(n, XLINK, "href").and_then(clean_href) {
                pc.frames.push(Frame {
                    href: Some(href),
                    inlines: Vec::new(),
                });
                stack.push(Step::Exit(before));
            }
        }
        // The link's own style (its colour and underline) is not text style.
        stack.extend(n.children().rev().map(|c| Step::Node(c, style)));
    }

    /// Reads the body of a note. A note inside a note has nowhere to go and
    /// is dropped.
    fn note<'a>(
        &mut self,
        n: Node<'a, '_>,
        ctx: Ctx<'a>,
    ) -> Result<Option<Vec<crate::model::Block>>> {
        if self.in_note {
            return Ok(None);
        }
        let Some(body) = child(n, TEXT, "note-body") else {
            return Ok(None);
        };
        let pending = std::mem::take(&mut self.pending);
        self.in_note = true;
        let mut flow = Flow::default();
        let inner = Ctx {
            depth: ctx.depth + 1,
            level: 0,
            list: None,
        };
        let result = self.container(body, inner, &mut flow);
        self.in_note = false;
        self.pending = pending;
        result?;
        let blocks = flow.finish();
        Ok((!blocks.is_empty()).then_some(blocks))
    }

    /// Stores the picture at `path` in the package.
    fn picture(&mut self, path: &str) -> Result<Option<MediaId>> {
        if let Some(hit) = self.pictures.get(path) {
            return Ok(*hit);
        }
        let found = if self.media.total_bytes() > MAX_MEDIA_BYTES {
            None
        } else {
            match self.zip.read_picture(path)? {
                Some(bytes) => self.store(bytes),
                None => None,
            }
        };
        self.pictures.insert(path.to_string(), found);
        Ok(found)
    }

    fn store(&mut self, bytes: Vec<u8>) -> Option<MediaId> {
        admit(bytes).map(|(mime, bytes)| {
            let name = format!(
                "image{}.{}",
                self.media.items().len() + 1,
                extension_for_mime(&mime)
            );
            self.media.add(&mime, bytes, &name)
        })
    }

    /// Reads a `draw:frame` that holds a picture. A picture that is outside
    /// the package, or that is not admitted, leaves its alternative text.
    pub(super) fn frame<'a>(
        &mut self,
        f: Node<'a, '_>,
        pc: &mut ParaCtx,
        ctx: Ctx<'a>,
    ) -> Result<()> {
        if let Some(tb) = child(f, DRAW, "text-box") {
            return self.text_box(tb, ctx);
        }
        let Some(image) = child(f, DRAW, "image") else {
            return Ok(());
        };
        let size = |name: &str| attr(f, SVG, name).and_then(length_pt).filter(|v| *v > 0.0);
        let alt = [child(f, SVG, "desc"), child(f, SVG, "title")]
            .into_iter()
            .flatten()
            .map(own_text)
            .find(|t| !t.is_empty())
            .unwrap_or_default();
        let found = if let Some(path) = attr(image, XLINK, "href").and_then(package_path) {
            self.picture(&path)?
        } else if let Some(data) = child(image, OFFICE, "binary-data") {
            if self.media.total_bytes() > MAX_MEDIA_BYTES {
                None
            } else {
                let text: String = data.children().filter_map(|c| c.text()).collect();
                base64_decode(&text).and_then(|bytes| self.store(bytes))
            }
        } else {
            None
        };
        match found {
            Some(media) => pc.push(Inline::Image {
                media,
                alt,
                width_pt: size("width"),
                height_pt: size("height"),
            }),
            None => {
                if !alt.is_empty() {
                    pc.text(&alt, Style::empty());
                }
            }
        }
        Ok(())
    }

    /// A paragraph that holds only a picture frame, for a frame found between
    /// blocks.
    pub(super) fn frame_inlines<'a>(
        &mut self,
        f: Node<'a, '_>,
        ctx: Ctx<'a>,
    ) -> Result<Vec<Inline>> {
        let mut pc = ParaCtx::new();
        self.frame(f, &mut pc, ctx)?;
        Ok(pc.finish())
    }
}
