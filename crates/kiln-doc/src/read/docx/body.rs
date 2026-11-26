//! The body reader: containers, paragraphs, tables, runs, notes and pictures.

use std::collections::HashMap;

use roxmltree::{Document as Xml, Node, NodeId};

use super::super::clean_href;
use super::super::flow::{Flow, Last, ListCounters};
use super::inline::*;
use super::numbering::Numbering;
use super::ooxml::*;
use super::package::{resolve_target, Rels};
use super::styles::{read_ppr, Kind, Styles};
use super::Caps;
use crate::error::{Error, Result};
use crate::limits::MAX_DEPTH;
use crate::limits::MAX_MEDIA_BYTES;
use crate::media::{admit, extension_for_mime};
use crate::model::{Align, Block, Cell, Inline, Media, MediaId, PageSetup, Style, Table};
use crate::zipped::Archive;

pub(super) struct Sem {
    pub(super) heading: Option<u8>,
    pub(super) kind: Kind,
    pub(super) list: Option<(u32, u8)>,
    pub(super) align: Align,
    pub(super) rule: bool,
}

pub(super) struct Reader<'r, 'x, 'z> {
    pub(super) zip: &'r mut Archive<'z>,
    pub(super) cancel: &'r dyn Fn() -> bool,
    pub(super) styles: Styles,
    pub(super) numbering: Numbering,
    /// The relationships of the document, the footnotes and the endnotes.
    pub(super) rels: [Rels; 3],
    pub(super) dirs: [String; 3],
    /// Which of those the part being read is.
    pub(super) part: usize,
    pub(super) in_note: bool,
    pub(super) counters: ListCounters,
    /// The notes (footnote or endnote, and id) that already have their text
    /// in the document. A later reference to one is written as its number.
    pub(super) noted: std::collections::HashSet<(bool, i64)>,
    pub(super) note_docs: [Option<&'r Xml<'x>>; 2],
    pub(super) note_ids: [HashMap<i64, NodeId>; 2],
    pub(super) media: Media,
    pub(super) pictures: HashMap<String, Option<MediaId>>,
    /// Bookmarks seen between paragraphs, for the next paragraph.
    pub(super) pending: Vec<String>,
    pub(super) page: Option<PageSetup>,
    pub(super) first_title: Option<String>,
    /// Blocks from text boxes met in the paragraph being read: they are put
    /// after it.
    pub(super) boxes: Vec<Block>,
    /// The nesting depth of the container being read.
    pub(super) depth: usize,
    pub(super) blocks: usize,
    pub(super) cells: usize,
    pub(super) ticks: usize,
    pub(super) caps: Caps,
}

/// The one branch of an `mc:AlternateContent` that is read: the first
/// `mc:Choice`, or the `mc:Fallback` when there is none. Any other element
/// of the markup-compatibility namespace is not read.
fn alternate_branch<'a, 'i>(n: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    if n.tag_name().name() != "AlternateContent" {
        return None;
    }
    let named = |name: &str| {
        n.children()
            .find(|x| x.is_element() && x.tag_name().name() == name)
    };
    named("Choice").or_else(|| named("Fallback"))
}

/// The text boxes under `root`, outermost first and in document order. A box
/// inside a box is left for the box's own read, and only one branch of an
/// `mc:AlternateContent` is looked at.
fn text_boxes<'a, 'i>(root: Node<'a, 'i>) -> Vec<Node<'a, 'i>> {
    let mut found = Vec::new();
    let mut stack: Vec<Node<'a, 'i>> = root.children().rev().collect();
    while let Some(n) = stack.pop() {
        if !n.is_element() {
            continue;
        }
        if n.tag_name().namespace() == Some(MC) {
            if let Some(pick) = alternate_branch(n) {
                stack.extend(pick.children().rev());
            }
            continue;
        }
        if is(n, "txbxContent") {
            found.push(n);
            continue;
        }
        stack.extend(n.children().rev());
    }
    found
}

/// Whether `n`, which is under `root`, is inside a text box.
fn in_text_box(n: Node<'_, '_>, root: Node<'_, '_>) -> bool {
    n.ancestors()
        .take_while(|a| *a != root)
        .any(|a| is(a, "txbxContent"))
}

pub(super) fn note_index(doc: Option<&Xml<'_>>) -> HashMap<i64, NodeId> {
    let mut ids = HashMap::new();
    if let Some(doc) = doc {
        for n in doc.root_element().children() {
            if !(is(n, "footnote") || is(n, "endnote")) {
                continue;
            }
            if attr(n, "type").is_some_and(|t| t != "normal") {
                continue;
            }
            if let Some(id) = num_attr(n, "id") {
                ids.insert(id, n.id());
            }
        }
    }
    ids
}

impl<'r, 'x, 'z> Reader<'r, 'x, 'z> {
    pub(super) fn tick(&mut self) -> Result<()> {
        self.ticks += 1;
        if self.ticks % 1024 == 0 && (self.cancel)() {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    pub(super) fn count_block(&mut self) -> Result<()> {
        self.blocks += 1;
        if self.blocks > self.caps.blocks {
            return Err(Error::TooLarge("it holds too many blocks"));
        }
        Ok(())
    }

    pub(super) fn count_cell(&mut self) -> Result<()> {
        self.cells += 1;
        if self.cells > self.caps.cells {
            return Err(Error::TooLarge("it holds too many table cells"));
        }
        Ok(())
    }

    /// Reads the block-level children of `root`. Wrappers are unwrapped. A
    /// table nested deeper than the cap is flattened into its container.
    pub(super) fn container<'a, 'i>(
        &mut self,
        root: Node<'a, 'i>,
        depth: usize,
        flow: &mut Flow,
    ) -> Result<()> {
        let saved = std::mem::replace(&mut self.depth, depth);
        let result = self.container_in(root, depth, flow);
        self.depth = saved;
        result
    }

    fn container_in<'a, 'i>(
        &mut self,
        root: Node<'a, 'i>,
        depth: usize,
        flow: &mut Flow,
    ) -> Result<()> {
        let mut stack: Vec<Node<'a, 'i>> = root.children().rev().collect();
        while let Some(n) = stack.pop() {
            if n.is_element() && n.tag_name().namespace() == Some(MC) {
                if let Some(pick) = alternate_branch(n) {
                    stack.extend(pick.children().rev());
                }
                continue;
            }
            if !n.is_element() || n.tag_name().namespace() != Some(W) {
                continue;
            }
            match n.tag_name().name() {
                "p" => self.paragraph(n, flow)?,
                "tbl" => {
                    if depth >= MAX_DEPTH {
                        let mut cells: Vec<Node<'a, 'i>> = Vec::new();
                        for tr in n.children().filter(|c| is(*c, "tr")) {
                            for tc in tr.children().filter(|c| is(*c, "tc")) {
                                cells.extend(tc.children());
                            }
                        }
                        stack.extend(cells.into_iter().rev());
                    } else {
                        self.table(n, depth, flow)?;
                    }
                }
                "sdt" => {
                    if let Some(content) = child(n, "sdtContent") {
                        stack.extend(content.children().rev());
                    }
                }
                "customXml" | "ins" | "moveTo" | "smartTag" => stack.extend(n.children().rev()),
                "sectPr" => self.section(n),
                "bookmarkStart" => {
                    if let Some(name) = attr(n, "name").filter(|a| *a != "_GoBack") {
                        self.pending.push(name.to_string());
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) fn section(&mut self, sect: Node<'_, '_>) {
        let Some(size) = child(sect, "pgSz") else {
            return;
        };
        let (Some(w), Some(h)) = (num_attr(size, "w"), num_attr(size, "h")) else {
            return;
        };
        if w <= 0 || h <= 0 {
            return;
        }
        let twips = |n: Option<Node<'_, '_>>, name: &str| -> f32 {
            n.and_then(|n| num_attr(n, name)).unwrap_or(1440) as f32 / 20.0
        };
        let mar = child(sect, "pgMar");
        self.page = Some(PageSetup {
            width_pt: w as f32 / 20.0,
            height_pt: h as f32 / 20.0,
            margins_pt: [
                twips(mar, "top"),
                twips(mar, "right"),
                twips(mar, "bottom"),
                twips(mar, "left"),
            ],
        });
    }

    pub(super) fn table<'a, 'i>(
        &mut self,
        tbl: Node<'a, 'i>,
        depth: usize,
        flow: &mut Flow,
    ) -> Result<()> {
        let grid: Vec<f64> = child(tbl, "tblGrid")
            .map(|g| {
                g.children()
                    .filter(|c| is(*c, "gridCol"))
                    .map(|c| num_attr(c, "w").unwrap_or(0).max(0) as f64)
                    .collect()
            })
            .unwrap_or_default();
        let mut rows: Vec<Vec<Cell>> = Vec::new();
        let mut head_rows = 0usize;
        let mut head_open = true;
        // For each grid column where a merged cell started: its row, its index
        // in that row, and the last row that continued it.
        let mut merges: HashMap<usize, (usize, usize, usize)> = HashMap::new();
        for tr in tbl.children().filter(|c| is(*c, "tr")) {
            self.tick()?;
            let ridx = rows.len();
            let is_head = child(tr, "trPr")
                .and_then(|p| child(p, "tblHeader"))
                .is_some_and(switch);
            let mut row: Vec<Cell> = Vec::new();
            let mut col = 0usize;
            for tc in tr.children().filter(|c| is(*c, "tc")) {
                let pr = child(tc, "tcPr");
                let span = pr
                    .and_then(|p| child(p, "gridSpan"))
                    .and_then(|n| num_attr(n, "val"))
                    .unwrap_or(1)
                    .clamp(1, 63) as usize;
                let vmerge = pr
                    .and_then(|p| child(p, "vMerge"))
                    .map(|n| attr(n, "val") == Some("restart"));
                if vmerge == Some(false) {
                    if let Some(entry) = merges.get_mut(&col) {
                        let (r, i, _) = *entry;
                        entry.2 = ridx;
                        if let Some(cell) = rows.get_mut(r).and_then(|row| row.get_mut(i)) {
                            cell.row_span += 1;
                            col += span;
                            continue;
                        }
                    }
                }
                self.count_cell()?;
                let mut cflow = Flow::default();
                self.container(tc, depth + 1, &mut cflow)?;
                let mut blocks = cflow.finish();
                let align = match blocks.first() {
                    Some(Block::Paragraph { align, .. }) => *align,
                    _ => Align::Left,
                };
                if align != Align::Left {
                    for b in blocks.iter_mut() {
                        if let Block::Paragraph { align: a, .. } = b {
                            if *a == align {
                                *a = Align::Left;
                            }
                        }
                    }
                }
                if vmerge == Some(true) {
                    merges.insert(col, (ridx, row.len(), ridx));
                } else {
                    merges.remove(&col);
                }
                row.push(Cell {
                    blocks,
                    col_span: span as u32,
                    row_span: 1,
                    align,
                });
                col += span;
            }
            merges.retain(|_, (_, _, last)| *last == ridx);
            if is_head && head_open && head_rows == ridx {
                head_rows += 1;
            } else {
                head_open = false;
            }
            rows.push(row);
        }
        self.count_block()?;
        let total: f64 = grid.iter().sum();
        let even = grid.windows(2).all(|w| (w[0] - w[1]).abs() <= 2.0);
        let widths = if grid.len() > 1 && !even && grid.iter().all(|g| *g > 0.0) {
            grid.iter().map(|g| (g / total) as f32).collect()
        } else {
            Vec::new()
        };
        flow.push_table(Table {
            look: None,
            caption: Vec::new(),
            head_rows,
            rows,
            widths,
        });
        Ok(())
    }

    pub(super) fn paragraph(&mut self, p: Node<'_, '_>, flow: &mut Flow) -> Result<()> {
        let outer = std::mem::take(&mut self.boxes);
        let result = self.paragraph_in(p, flow);
        for block in std::mem::replace(&mut self.boxes, outer) {
            flow.push_block(block);
        }
        result
    }

    fn paragraph_in(&mut self, p: Node<'_, '_>, flow: &mut Flow) -> Result<()> {
        self.tick()?;
        let ppr = child(p, "pPr");
        let direct = ppr.map(read_ppr).unwrap_or_default();
        if let Some(sect) = ppr.and_then(|n| child(n, "sectPr")) {
            self.section(sect);
        }
        let style_id = ppr
            .and_then(|n| child(n, "pStyle"))
            .and_then(|n| attr(n, "val"))
            .or(self.styles.default_para.as_deref());
        let rs = style_id
            .map(|id| self.styles.resolve(id))
            .unwrap_or_default();
        let heading = match direct.outline {
            Some(v) if v <= 8 => Some(v + 1),
            Some(_) => None,
            None => rs.heading,
        }
        .map(|l| l.min(6));
        let num_id = direct.num_id.or(rs.num_id).filter(|n| *n != 0);
        let list = num_id.map(|n| (n, direct.ilvl.or(rs.ilvl).unwrap_or(0)));
        let align = direct.align.or(rs.align).unwrap_or(Align::Left);
        let plain_style = heading.is_some() || rs.kind != Kind::Normal;
        let mut base = Style::empty();
        if !plain_style {
            if rs.bold {
                base |= Style::BOLD;
            }
            if rs.italic {
                base |= Style::ITALIC;
            }
        }

        let mut pc = ParaCtx::new();
        self.runs(p, base, &mut pc)?;
        let (inlines, splits, rule) = pc.finish();
        if direct.page_break.unwrap_or(rs.page_break) {
            self.count_block()?;
            flow.push_block(Block::PageBreak);
        }
        if rs.title && self.first_title.is_none() && !is_blank(&inlines) {
            self.first_title = Some(plain_text(&inlines));
        }
        let sem = Sem {
            heading,
            kind: rs.kind,
            list,
            align,
            rule: rule || direct.border,
        };
        if splits.is_empty() {
            return self.emit_chunk(flow, &sem, inlines);
        }
        let plain = Sem {
            heading: None,
            kind: Kind::Normal,
            list: None,
            align,
            rule: false,
        };
        let mut it = inlines.into_iter();
        let mut start = 0;
        let bounds: Vec<usize> = splits.iter().copied().chain([usize::MAX]).collect();
        for (n, end) in bounds.into_iter().enumerate() {
            let chunk: Vec<Inline> = it.by_ref().take(end.saturating_sub(start)).collect();
            start += chunk.len();
            if n == 0 {
                if !chunk.is_empty() {
                    self.emit_chunk(flow, &sem, chunk)?;
                }
            } else if !is_blank(&chunk) {
                self.emit_chunk(flow, &plain, chunk)?;
            }
            if n < splits.len() {
                self.count_block()?;
                flow.push_block(Block::PageBreak);
            }
        }
        Ok(())
    }

    pub(super) fn emit_chunk(
        &mut self,
        flow: &mut Flow,
        sem: &Sem,
        mut inlines: Vec<Inline>,
    ) -> Result<()> {
        let blank = is_blank(&inlines);
        if blank {
            for i in &inlines {
                if let Inline::Anchor(a) = i {
                    self.pending.push(a.clone());
                }
            }
        }
        if sem.rule && blank {
            self.pending.clear();
            self.count_block()?;
            flow.push_block(Block::Rule);
            return Ok(());
        }
        if let Some(level) = sem.heading {
            if blank {
                return Ok(());
            }
            self.count_block()?;
            let pending = std::mem::take(&mut self.pending);
            let mut id = pending.into_iter().next();
            if let Some(Inline::Anchor(name)) = inlines.first() {
                id = Some(name.clone());
                inlines.remove(0);
            }
            flow.push_block(Block::Heading {
                level,
                content: inlines,
                id,
            });
            return Ok(());
        }
        if sem.kind == Kind::Code {
            if blank && flow.last != Last::Code {
                return Ok(());
            }
            self.count_block()?;
            flow.push_code(code_text(&inlines));
            return Ok(());
        }
        if let Some((num, lvl)) = sem.list {
            self.count_block()?;
            let ordered = self.numbering.ordered(num, lvl);
            let ordered = self.counters.count(num, lvl, ordered);
            let mut content = pending_anchors(std::mem::take(&mut self.pending));
            content.append(&mut inlines);
            flow.add_item(
                num,
                lvl,
                ordered,
                Block::Paragraph {
                    content,
                    align: sem.align,
                },
            );
            return Ok(());
        }
        if blank {
            return Ok(());
        }
        self.count_block()?;
        let mut content = pending_anchors(std::mem::take(&mut self.pending));
        content.append(&mut inlines);
        match sem.kind {
            Kind::Quote => flow.push_quote(Block::Paragraph {
                content,
                align: sem.align,
            }),
            Kind::Caption => flow.hold_caption(content),
            Kind::ListContinue => flow.add_continuation(Block::Paragraph {
                content,
                align: sem.align,
            }),
            _ => flow.push_block(Block::Paragraph {
                content,
                align: sem.align,
            }),
        }
        Ok(())
    }

    /// Reads the runs and wrappers under a paragraph, without recursion.
    pub(super) fn runs<'a, 'i>(
        &mut self,
        root: Node<'a, 'i>,
        base: Style,
        pc: &mut ParaCtx,
    ) -> Result<()> {
        enum Step<'a, 'i> {
            Node(Node<'a, 'i>),
            Exit(usize),
        }
        let mut stack: Vec<Step<'a, 'i>> = root.children().rev().map(Step::Node).collect();
        while let Some(step) = stack.pop() {
            let n = match step {
                Step::Exit(len) => {
                    pc.close_to(len);
                    continue;
                }
                Step::Node(n) => n,
            };
            if n.is_element() && n.tag_name().namespace() == Some(MC) {
                if let Some(pick) = alternate_branch(n) {
                    stack.extend(pick.children().rev().map(Step::Node));
                }
                continue;
            }
            if !n.is_element() || n.tag_name().namespace() != Some(W) {
                continue;
            }
            match n.tag_name().name() {
                "r" => self.run(n, base, pc)?,
                "hyperlink" => {
                    let before = pc.frames.len();
                    if before <= MAX_DEPTH {
                        if let Some(href) = self.link_href(n) {
                            pc.frames.push(Frame {
                                kind: FrameKind::Link(href),
                                inlines: Vec::new(),
                            });
                            stack.push(Step::Exit(before));
                        }
                    }
                    stack.extend(n.children().rev().map(Step::Node));
                }
                "fldSimple" => {
                    let before = pc.frames.len();
                    if before <= MAX_DEPTH {
                        if let Some(href) = attr(n, "instr").and_then(field_href) {
                            pc.frames.push(Frame {
                                kind: FrameKind::Link(href),
                                inlines: Vec::new(),
                            });
                            stack.push(Step::Exit(before));
                        }
                    }
                    stack.extend(n.children().rev().map(Step::Node));
                }
                "sdt" => {
                    if let Some(content) = child(n, "sdtContent") {
                        stack.extend(content.children().rev().map(Step::Node));
                    }
                }
                "ins" | "moveTo" | "smartTag" | "customXml" | "bdo" | "dir" => {
                    stack.extend(n.children().rev().map(Step::Node));
                }
                "bookmarkStart" => {
                    if let Some(name) = attr(n, "name").filter(|a| *a != "_GoBack") {
                        pc.push(Inline::Anchor(name.to_string()));
                    }
                }
                _ => {}
            }
        }
        pc.close_to(1);
        Ok(())
    }

    pub(super) fn link_href(&self, n: Node<'_, '_>) -> Option<String> {
        let anchor = attr(n, "anchor").filter(|a| !a.is_empty());
        if let Some(id) = n.attribute((R, "id")) {
            let rel = self.rels[self.part].by_id.get(id)?;
            let mut target = rel.target.clone();
            if let Some(a) = anchor {
                target.push('#');
                target.push_str(a);
            }
            return clean_href(&target);
        }
        anchor.and_then(|a| clean_href(&format!("#{a}")))
    }

    pub(super) fn run(&mut self, r: Node<'_, '_>, base: Style, pc: &mut ParaCtx) -> Result<()> {
        let mut style = base;
        if let Some(rpr) = child(r, "rPr") {
            if child(rpr, "vanish").is_some_and(switch) {
                return Ok(());
            }
            if let Some(id) = child(rpr, "rStyle").and_then(|n| attr(n, "val")) {
                let rs = self.styles.resolve(id);
                set(&mut style, Style::BOLD, rs.bold);
                set(&mut style, Style::ITALIC, rs.italic);
                if rs.mono {
                    style |= Style::CODE;
                }
            }
            for p in rpr.children().filter(|c| c.is_element()) {
                if p.tag_name().namespace() != Some(W) {
                    continue;
                }
                let on = switch(p);
                match p.tag_name().name() {
                    "b" => set(&mut style, Style::BOLD, on),
                    "i" => set(&mut style, Style::ITALIC, on),
                    "u" => set(&mut style, Style::UNDERLINE, on),
                    "strike" | "dstrike" => set(&mut style, Style::STRIKE, on),
                    "caps" | "smallCaps" => set(&mut style, Style::SMALLCAPS, on),
                    "vertAlign" => match attr(p, "val") {
                        Some("superscript") => {
                            style.insert(Style::SUP);
                            style.remove(Style::SUB);
                        }
                        Some("subscript") => {
                            style.insert(Style::SUB);
                            style.remove(Style::SUP);
                        }
                        _ => {
                            style.remove(Style::SUP);
                            style.remove(Style::SUB);
                        }
                    },
                    "rFonts" if is_mono_font(p) => style |= Style::CODE,
                    _ => {}
                }
            }
        }
        let mut stack: Vec<Node<'_, '_>> = r.children().rev().collect();
        while let Some(c) = stack.pop() {
            if !c.is_element() {
                continue;
            }
            let ns = c.tag_name().namespace();
            if ns == Some(MC) {
                if let Some(pick) = alternate_branch(c) {
                    stack.extend(pick.children().rev());
                }
                continue;
            }
            if ns != Some(W) {
                continue;
            }
            match c.tag_name().name() {
                "t" => pc.push_text(c.text().unwrap_or(""), style),
                "tab" | "ptab" => pc.push_text("\t", style),
                "noBreakHyphen" => pc.push_text("\u{2011}", style),
                "br" => match attr(c, "type") {
                    Some("page") => {
                        if pc.frames.len() == 1 {
                            let at = pc.frames[0].inlines.len();
                            pc.splits.push(at);
                        }
                    }
                    _ => pc.push(Inline::Break),
                },
                "cr" => pc.push(Inline::Break),
                "instrText" => {
                    if let Some(Frame {
                        kind:
                            FrameKind::Field {
                                instr,
                                in_instr: true,
                                ..
                            },
                        ..
                    }) = pc.frames.last_mut()
                    {
                        instr.push_str(c.text().unwrap_or(""));
                    }
                }
                "fldChar" => match attr(c, "fldCharType") {
                    Some("begin") => {
                        if pc.frames.len() <= MAX_DEPTH {
                            pc.frames.push(Frame {
                                kind: FrameKind::Field {
                                    instr: String::new(),
                                    in_instr: true,
                                    href: None,
                                },
                                inlines: Vec::new(),
                            });
                        } else {
                            pc.ignored_fields += 1;
                        }
                    }
                    Some("separate") => {
                        if let Some(Frame {
                            kind:
                                FrameKind::Field {
                                    instr,
                                    in_instr,
                                    href,
                                },
                            ..
                        }) = pc.frames.last_mut()
                        {
                            *in_instr = false;
                            *href = field_href(instr);
                        }
                    }
                    Some("end") => {
                        if pc.ignored_fields > 0 {
                            pc.ignored_fields -= 1;
                        } else if matches!(
                            pc.frames.last().map(|f| &f.kind),
                            Some(FrameKind::Field { .. })
                        ) {
                            let len = pc.frames.len() - 1;
                            pc.close_to(len);
                        }
                    }
                    _ => {}
                },
                "drawing" => self.drawing(c, pc)?,
                "pict" => self.pict(c, pc)?,
                "footnoteReference" | "endnoteReference" => {
                    let end = c.tag_name().name() == "endnoteReference";
                    if let Some(id) = num_attr(c, "id") {
                        if self.noted.contains(&(end, id)) {
                            pc.push(Inline::Text {
                                text: format!("[{id}]"),
                                style: Default::default(),
                            });
                        } else if let Some(blocks) = self.note(end, id)? {
                            self.noted.insert((end, id));
                            pc.push(Inline::Note(blocks));
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) fn note(&mut self, end: bool, id: i64) -> Result<Option<Vec<Block>>> {
        if self.in_note {
            return Ok(None);
        }
        let idx = usize::from(end);
        let Some(doc) = self.note_docs[idx] else {
            return Ok(None);
        };
        let Some(node) = self.note_ids[idx]
            .get(&id)
            .and_then(|nid| doc.get_node(*nid))
        else {
            return Ok(None);
        };
        let (part, pending) = (self.part, std::mem::take(&mut self.pending));
        self.part = 1 + idx;
        self.in_note = true;
        let mut flow = Flow::default();
        let result = self.container(node, 2, &mut flow);
        self.part = part;
        self.in_note = false;
        self.pending = pending;
        result?;
        let mut blocks = flow.finish();
        if let Some(Block::Paragraph { content, .. }) = blocks.first_mut() {
            if let Some(Inline::Text { text, .. }) = content.first_mut() {
                *text = text.trim_start().to_string();
            }
        }
        Ok(Some(blocks))
    }

    /// Stores the picture that the relationship `rid` names, when it names a
    /// part inside the package.
    pub(super) fn picture(&mut self, rid: &str) -> Result<Option<MediaId>> {
        let Some(rel) = self.rels[self.part].by_id.get(rid) else {
            return Ok(None);
        };
        if rel.external {
            return Ok(None);
        }
        let Some(path) = resolve_target(&self.dirs[self.part], &rel.target) else {
            return Ok(None);
        };
        if let Some(hit) = self.pictures.get(&path) {
            return Ok(*hit);
        }
        let found = if self.media.total_bytes() > MAX_MEDIA_BYTES {
            None
        } else {
            match self.zip.read_picture(&path)? {
                Some(bytes) => admit(bytes).map(|(mime, bytes)| {
                    let name = format!(
                        "image{}.{}",
                        self.media.items().len() + 1,
                        extension_for_mime(&mime)
                    );
                    self.media.add(&mime, bytes, &name)
                }),
                None => None,
            }
        };
        self.pictures.insert(path, found);
        Ok(found)
    }

    pub(super) fn emit_picture(
        &mut self,
        pc: &mut ParaCtx,
        found: Option<MediaId>,
        alt: String,
        size: (Option<f32>, Option<f32>),
    ) {
        match found {
            Some(media) => pc.push(Inline::Image {
                media,
                alt,
                width_pt: size.0,
                height_pt: size.1,
            }),
            None => pc.push_text(&alt, Style::empty()),
        }
    }

    /// Reads the text boxes under `n` into `self.boxes`. A box nested past
    /// the depth cap is flattened to plain paragraphs.
    fn read_boxes(&mut self, n: Node<'_, '_>) -> Result<()> {
        for tb in text_boxes(n) {
            if self.depth >= MAX_DEPTH {
                self.flat_box(tb)?;
                continue;
            }
            let pending = std::mem::take(&mut self.pending);
            let mut flow = Flow::default();
            let result = self.container(tb, self.depth + 1, &mut flow);
            self.pending = pending;
            result?;
            self.boxes.extend(flow.finish());
        }
        Ok(())
    }

    fn flat_box(&mut self, tb: Node<'_, '_>) -> Result<()> {
        for p in tb.descendants().filter(|d| is(*d, "p")) {
            self.tick()?;
            let text: String = p
                .descendants()
                .filter(|t| is(*t, "t"))
                .filter_map(|t| t.text())
                .collect();
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !text.is_empty() {
                self.count_block()?;
                self.boxes.push(Block::Paragraph {
                    content: vec![Inline::Text {
                        text,
                        style: Style::empty(),
                    }],
                    align: Align::Left,
                });
            }
        }
        Ok(())
    }

    pub(super) fn drawing(&mut self, d: Node<'_, '_>, pc: &mut ParaCtx) -> Result<()> {
        self.read_boxes(d)?;
        let Some(holder) = d
            .children()
            .find(|c| c.is_element() && matches!(c.tag_name().name(), "inline" | "anchor"))
        else {
            return Ok(());
        };
        let emu = |n: Node<'_, '_>, name: &str| {
            n.attribute(name)
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|v| *v > 0.0)
                .map(|v| (v / 12700.0) as f32)
        };
        let extent = holder.children().find(|c| {
            c.is_element()
                && c.tag_name().namespace() == Some(WP)
                && c.tag_name().name() == "extent"
        });
        let size = extent.map_or((None, None), |e| (emu(e, "cx"), emu(e, "cy")));
        let alt = holder
            .children()
            .find(|c| {
                c.is_element()
                    && c.tag_name().namespace() == Some(WP)
                    && c.tag_name().name() == "docPr"
            })
            .and_then(|p| {
                p.attribute("descr")
                    .filter(|s| !s.is_empty())
                    .or_else(|| p.attribute("title"))
            })
            .unwrap_or("")
            .to_string();
        let blip = holder.descendants().find(|c| {
            c.is_element()
                && c.tag_name().namespace() == Some(A)
                && c.tag_name().name() == "blip"
                && !in_text_box(*c, holder)
        });
        let found = match blip.and_then(|b| b.attribute((R, "embed"))) {
            Some(rid) => self.picture(rid)?,
            None => None,
        };
        self.emit_picture(pc, found, alt, size);
        Ok(())
    }

    pub(super) fn pict(&mut self, n: Node<'_, '_>, pc: &mut ParaCtx) -> Result<()> {
        self.read_boxes(n)?;
        for d in n
            .descendants()
            .filter(|d| d.is_element() && !in_text_box(*d, n))
        {
            if d.tag_name().namespace() != Some(V) {
                continue;
            }
            match d.tag_name().name() {
                "imagedata" => {
                    let rid = d.attribute((R, "id")).or_else(|| d.attribute((O, "relid")));
                    let shape = d.parent().filter(|s| s.is_element());
                    let style = shape.and_then(|s| s.attribute("style")).unwrap_or("");
                    let alt = shape
                        .and_then(|s| s.attribute("alt"))
                        .unwrap_or("")
                        .to_string();
                    let found = match rid {
                        Some(rid) => self.picture(rid)?,
                        None => None,
                    };
                    let size = (css_pt(style, "width"), css_pt(style, "height"));
                    self.emit_picture(pc, found, alt, size);
                }
                "rect" | "line" if d.attribute((O, "hr")) == Some("t") => pc.rule = true,
                _ => {}
            }
        }
        Ok(())
    }
}
