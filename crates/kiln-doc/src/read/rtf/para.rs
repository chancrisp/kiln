//! Ending a paragraph: what block it is, and which container it goes to.

use std::mem::take;

use super::defs::{Gs, Kind, Pn};
use super::table::Ctx;
use super::Rtf;
use crate::error::Result;
use crate::model::{Align, Block, Inline, Ordered};
use crate::read::flow::{Flow, Last};

/// What a paragraph's properties say it is.
struct Sem {
    heading: Option<u8>,
    kind: Kind,
    list: Option<(u32, u8, Option<Ordered>)>,
    rule: bool,
    align: Align,
    title: bool,
}

/// Whether the inlines hold nothing that shows: no text but white space, and
/// no picture or link.
fn is_blank(inlines: &[Inline]) -> bool {
    inlines.iter().all(|i| match i {
        Inline::Text { text, .. } => text.trim().is_empty(),
        Inline::Break | Inline::Anchor(_) => true,
        _ => false,
    })
}

fn plain_text(inlines: &[Inline]) -> String {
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
    out
}

fn code_text(inlines: &[Inline]) -> String {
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

impl Rtf<'_> {
    pub(super) fn ctx(&mut self) -> &mut Ctx {
        if self.ctxs.is_empty() {
            self.ctxs.push(Ctx::default());
        }
        let last = self.ctxs.len() - 1;
        &mut self.ctxs[last]
    }

    /// The heading level, kind and title-ness that a style and the styles
    /// it is based on give.
    fn resolve(&self, id: i32) -> (Option<u8>, Kind, bool) {
        let mut heading = None;
        let mut kind = Kind::Normal;
        let mut title = false;
        let (mut heading_done, mut kind_done) = (false, false);
        let mut cur = Some(id);
        for step in 0..32 {
            let Some(def) = cur.and_then(|i| self.styles.get(&i)) else {
                break;
            };
            if !heading_done {
                match def.outline {
                    Some(v) if v <= 8 => {
                        heading = Some(v + 1);
                        heading_done = true;
                    }
                    Some(_) => heading_done = true,
                    // A style based on Title (Author, Date) is not a title.
                    None => {
                        if let Some(level) =
                            def.name_heading.filter(|_| !def.name_title || step == 0)
                        {
                            heading = Some(level);
                            title = def.name_title;
                            heading_done = true;
                        }
                    }
                }
            }
            if !kind_done && def.kind != Kind::Normal {
                kind = def.kind;
                kind_done = true;
            }
            cur = def.based_on;
        }
        (heading, kind, title)
    }

    fn semantics(&self, g: &Gs, legacy: Option<Pn>) -> Sem {
        let (style_heading, kind, title) = if g.pstyle >= 0 {
            self.resolve(g.pstyle)
        } else {
            (None, Kind::Normal, false)
        };
        let heading = match g.outline {
            Some(v) if v <= 8 => Some(v + 1),
            Some(_) => None,
            None => style_heading,
        }
        .map(|l| l.min(6));
        let list = if g.ls > 0 {
            let def = self
                .overrides
                .get(&g.ls)
                .and_then(|id| self.lists.get(id))
                .or_else(|| self.lists.get(&g.ls));
            match def {
                Some(d) => d.ordered(g.ilvl).map(|o| (g.ls as u32, g.ilvl, o)),
                None => Some((g.ls as u32, g.ilvl, None)),
            }
        } else {
            // A paragraph without `\ls` that a legacy `\pn` or `\pntext`
            // marks is a list item too.
            legacy.map(|pn| {
                let id = 0x4000_0000 + if pn.bullet { 0 } else { 1 + pn.style as u32 };
                (id, pn.level, pn.ordered())
            })
        };
        Sem {
            heading,
            kind,
            list,
            rule: g.rule,
            align: g.align,
            title: title && g.outline.is_none(),
        }
    }

    /// The flow that paragraphs go to: the cell being read, or the context's.
    fn take_flow(&mut self, into_row: bool) -> Flow {
        let ctx = self.ctx();
        match (into_row, ctx.row.as_mut()) {
            (true, Some(row)) => take(&mut row.cell),
            _ => take(&mut ctx.flow),
        }
    }

    fn put_flow(&mut self, into_row: bool, flow: Flow) {
        let ctx = self.ctx();
        match (into_row, ctx.row.as_mut()) {
            (true, Some(row)) => row.cell = flow,
            _ => ctx.flow = flow,
        }
    }

    /// `\page`: ends the paragraph that it interrupts.
    pub(super) fn page_break(&mut self) -> Result<()> {
        self.flush_run();
        // A blank paragraph is consumed here, so that a run of page breaks
        // does not rescan the same inlines.
        let open = take(&mut self.ctx().inlines);
        if is_blank(&open) {
            for i in &open {
                if let Inline::Anchor(a) = i {
                    self.anchors.push(a.clone());
                }
            }
        } else {
            self.ctx().inlines = open;
            self.end_paragraph(false)?;
        }
        let g = *self.gs();
        let into_row = g.intbl || self.ctx().row.is_some();
        self.count_block()?;
        let mut flow = self.take_flow(into_row);
        flow.push_block(Block::PageBreak);
        self.put_flow(into_row, flow);
        self.after_page = true;
        Ok(())
    }

    /// Ends the paragraph that is open, if it holds anything: a paragraph
    /// that no `\par` ended and that is empty is not a block.
    pub(super) fn end_open(&mut self, cell_end: bool) -> Result<()> {
        self.flush_run();
        if self.ctx().inlines.is_empty() {
            if cell_end {
                self.ensure_row();
            }
            return Ok(());
        }
        self.end_paragraph(cell_end)
    }

    /// Ends the paragraph that has been read. `cell_end` means a `\cell` ended
    /// it, so it is in the table row whatever its properties say.
    pub(super) fn end_paragraph(&mut self, cell_end: bool) -> Result<()> {
        self.flush_run();
        self.serial += 1;
        let g = *self.gs();
        let legacy = self.pn.or(take(&mut self.pn_text));
        let inlines = take(&mut self.ctx().inlines);
        if inlines.is_empty() && take(&mut self.after_page) {
            return Ok(());
        }
        self.after_page = false;
        let into_row = cell_end || g.intbl || self.ctx().row.is_some();
        if into_row {
            self.ensure_row();
        } else {
            self.close_table()?;
        }
        let sem = self.semantics(&g, legacy);
        if sem.title && self.first_title.is_none() && !is_blank(&inlines) {
            self.first_title = Some(plain_text(&inlines).trim().to_string());
        }
        let mut flow = self.take_flow(into_row);
        let result = self.emit(&mut flow, &sem, g.page_before, inlines);
        self.put_flow(into_row, flow);
        result
    }

    fn emit(
        &mut self,
        flow: &mut Flow,
        sem: &Sem,
        page_before: bool,
        mut inlines: Vec<Inline>,
    ) -> Result<()> {
        let blank = is_blank(&inlines);
        if blank {
            for i in &inlines {
                if let Inline::Anchor(a) = i {
                    self.anchors.push(a.clone());
                }
            }
        }
        if sem.rule && blank {
            self.anchors.clear();
            self.count_block()?;
            flow.push_block(Block::Rule);
            return Ok(());
        }
        if page_before && !blank {
            self.count_block()?;
            flow.push_block(Block::PageBreak);
        }
        if let Some(level) = sem.heading {
            if blank {
                return Ok(());
            }
            self.count_block()?;
            let mut id = take(&mut self.anchors).into_iter().next();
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
        if let Some((num, lvl, ordered)) = sem.list {
            self.count_block()?;
            let mut content: Vec<Inline> = take(&mut self.anchors)
                .into_iter()
                .map(Inline::Anchor)
                .collect();
            content.append(&mut inlines);
            // A legacy list gives its own number to each item.
            let ordered = if num < 0x4000_0000 {
                self.counters.count(num, lvl, ordered)
            } else {
                ordered
            };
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
        let mut content: Vec<Inline> = take(&mut self.anchors)
            .into_iter()
            .map(Inline::Anchor)
            .collect();
        content.append(&mut inlines);
        let para = Block::Paragraph {
            content,
            align: sem.align,
        };
        match sem.kind {
            Kind::Quote => flow.push_quote(para),
            Kind::Caption => match para {
                Block::Paragraph { content, .. } => flow.hold_caption(content),
                other => flow.push_block(other),
            },
            Kind::ListContinue => flow.add_continuation(para),
            _ => flow.push_block(para),
        }
        Ok(())
    }
}
