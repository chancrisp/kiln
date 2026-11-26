//! The builder that a reader of word-processor files uses for one container
//! (the body, a table cell or a note): it turns a flat run of paragraphs into
//! nested lists, quotes, code blocks and captioned tables.

use crate::limits::MAX_DEPTH;
use crate::model::{Align, Block, Inline, Ordered, Table};

#[derive(PartialEq, Eq, Clone, Copy)]
pub(crate) enum Last {
    Other,
    Quote,
    Code,
}

/// How many items each (list, level) has had so far in the document. A list
/// that a paragraph interrupts and that goes on afterwards carries on its
/// numbers, and an item at a level restarts the levels below it.
#[derive(Default)]
pub(crate) struct ListCounters {
    /// For each list, the items so far at each level, from level 0. The vector
    /// ends at the level of the list's latest item, so one item costs no more
    /// than the levels (at most 256) and not the number of lists.
    seen: std::collections::HashMap<u32, Vec<u32>>,
}

impl ListCounters {
    /// Counts an item of list `num` at level `lvl`, and returns `ordered`
    /// with its start moved on by the items already counted.
    pub(crate) fn count(&mut self, num: u32, lvl: u8, ordered: Option<Ordered>) -> Option<Ordered> {
        let lvl = usize::from(lvl);
        let before = match self.seen.get_mut(&num) {
            Some(levels) => {
                levels.resize(levels.len().max(lvl + 1), 0);
                let before = levels[lvl];
                levels[lvl] = before.saturating_add(1);
                // An item restarts the levels below it.
                levels.truncate(lvl + 1);
                before
            }
            None => {
                if self.seen.len() < 4096 {
                    let mut levels = vec![0; lvl + 1];
                    levels[lvl] = 1;
                    self.seen.insert(num, levels);
                }
                0
            }
        };
        ordered.map(|mut o| {
            o.start = o.start.saturating_add(before);
            o
        })
    }
}

pub(crate) struct OpenList {
    pub(crate) num: u32,
    pub(crate) lvl: u8,
    pub(crate) ordered: Option<Ordered>,
    pub(crate) items: Vec<Vec<Block>>,
}

pub(crate) struct Flow {
    pub(crate) blocks: Vec<Block>,
    pub(crate) lists: Vec<OpenList>,
    pub(crate) last: Last,
    pub(crate) caption: Option<Vec<Inline>>,
}

impl Default for Flow {
    fn default() -> Self {
        Flow {
            blocks: Vec::new(),
            lists: Vec::new(),
            last: Last::Other,
            caption: None,
        }
    }
}

impl Flow {
    pub(crate) fn pop_list(&mut self) {
        let Some(l) = self.lists.pop() else {
            return;
        };
        let block = Block::List {
            ordered: l.ordered,
            items: l.items,
        };
        match self.lists.last_mut() {
            Some(parent) => {
                if parent.items.is_empty() {
                    parent.items.push(Vec::new());
                }
                if let Some(item) = parent.items.last_mut() {
                    item.push(block);
                }
            }
            None => self.blocks.push(block),
        }
    }

    pub(crate) fn flush_caption(&mut self) {
        if let Some(content) = self.caption.take() {
            self.blocks.push(Block::Paragraph {
                content,
                align: Align::Left,
            });
        }
    }

    /// Ends the open lists and the held caption, before a block that is not
    /// an item.
    pub(crate) fn settle(&mut self) {
        while !self.lists.is_empty() {
            self.pop_list();
        }
        self.flush_caption();
    }

    pub(crate) fn push_block(&mut self, block: Block) {
        self.settle();
        self.blocks.push(block);
        self.last = Last::Other;
    }

    pub(crate) fn push_table(&mut self, mut table: Table) {
        while !self.lists.is_empty() {
            self.pop_list();
        }
        if let Some(caption) = self.caption.take() {
            table.caption = caption;
        }
        self.blocks.push(Block::Table(table));
        self.last = Last::Other;
    }

    pub(crate) fn push_quote(&mut self, para: Block) {
        self.settle();
        if self.last == Last::Quote {
            if let Some(Block::Quote(inner)) = self.blocks.last_mut() {
                inner.push(para);
                return;
            }
        }
        self.blocks.push(Block::Quote(vec![para]));
        self.last = Last::Quote;
    }

    pub(crate) fn push_code(&mut self, text: String) {
        self.settle();
        if self.last == Last::Code {
            if let Some(Block::Code { text: all, .. }) = self.blocks.last_mut() {
                all.push('\n');
                all.push_str(&text);
                return;
            }
        }
        self.blocks.push(Block::Code { text, lang: None });
        self.last = Last::Code;
    }

    pub(crate) fn hold_caption(&mut self, content: Vec<Inline>) {
        self.settle();
        self.caption = Some(content);
        self.last = Last::Other;
    }

    pub(crate) fn add_item(&mut self, num: u32, lvl: u8, ordered: Option<Ordered>, para: Block) {
        self.flush_caption();
        self.last = Last::Other;
        while self.lists.last().is_some_and(|top| top.lvl > lvl) {
            self.pop_list();
        }
        if let Some(top) = self.lists.last_mut() {
            if top.lvl == lvl && top.num == num {
                top.items.push(vec![para]);
                return;
            }
        }
        if self.lists.last().is_some_and(|top| top.lvl == lvl) {
            self.pop_list();
        }
        if self.lists.len() >= MAX_DEPTH {
            if let Some(top) = self.lists.last_mut() {
                top.items.push(vec![para]);
                return;
            }
        }
        self.lists.push(OpenList {
            num,
            lvl,
            ordered,
            items: vec![vec![para]],
        });
    }

    /// A paragraph that continues the last list item, or a plain paragraph
    /// when no list is open.
    pub(crate) fn add_continuation(&mut self, para: Block) {
        if let Some(top) = self.lists.last_mut() {
            if top.items.is_empty() {
                top.items.push(Vec::new());
            }
            if let Some(item) = top.items.last_mut() {
                item.push(para);
                return;
            }
        }
        self.push_block(para);
    }

    pub(crate) fn finish(mut self) -> Vec<Block> {
        self.settle();
        self.blocks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(c: &mut ListCounters, num: u32, lvl: u8) -> u32 {
        c.count(num, lvl, Some(Ordered::default())).unwrap().start
    }

    #[test]
    fn a_list_carries_on_after_an_interruption_and_levels_restart() {
        let mut c = ListCounters::default();
        assert_eq!(start(&mut c, 1, 0), 1);
        assert_eq!(start(&mut c, 1, 0), 2);
        assert_eq!(start(&mut c, 1, 1), 1);
        assert_eq!(start(&mut c, 1, 1), 2);
        // Another list has its own counts.
        assert_eq!(start(&mut c, 2, 0), 1);
        // An item at level 0 restarts level 1.
        assert_eq!(start(&mut c, 1, 0), 3);
        assert_eq!(start(&mut c, 1, 1), 1);
        // A deeper level that was skipped starts at 1.
        assert_eq!(start(&mut c, 1, 3), 1);
    }

    #[test]
    fn many_lists_cost_no_more_per_item_than_few() {
        let mut c = ListCounters::default();
        for num in 0..4096 {
            start(&mut c, num, 0);
        }
        let started = std::time::Instant::now();
        for i in 0..2_000_000u32 {
            start(&mut c, i % 4096, 0);
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }
}
