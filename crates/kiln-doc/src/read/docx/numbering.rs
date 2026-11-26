//! Numbering definitions: whether a list is bulleted or counted.

use std::collections::HashMap;

use roxmltree::{Document as Xml, Node};

use super::ooxml::{attr, child, is, num_attr};
use crate::model::{NumStyle, Ordered};

pub(super) struct LvlDef {
    pub(super) fmt: Option<String>,
    pub(super) start: Option<u32>,
}

#[derive(Default)]
pub(super) struct NumDef {
    pub(super) abstract_id: u32,
    pub(super) overrides: HashMap<u8, LvlDef>,
}

#[derive(Default)]
pub(super) struct Numbering {
    pub(super) abstracts: HashMap<u32, HashMap<u8, LvlDef>>,
    pub(super) nums: HashMap<u32, NumDef>,
}

pub(super) fn read_lvl(n: Node<'_, '_>) -> LvlDef {
    LvlDef {
        fmt: child(n, "numFmt")
            .and_then(|f| attr(f, "val"))
            .map(str::to_string),
        start: child(n, "start")
            .and_then(|f| num_attr(f, "val"))
            .map(|v| v.clamp(0, i64::from(u32::MAX)) as u32),
    }
}

impl Numbering {
    pub(super) fn parse(xml: &Xml<'_>) -> Numbering {
        let mut numbering = Numbering::default();
        for n in xml.root_element().children() {
            if is(n, "abstractNum") {
                let Some(id) = num_attr(n, "abstractNumId") else {
                    continue;
                };
                let mut levels = HashMap::new();
                for lvl in n.children().filter(|c| is(*c, "lvl")) {
                    if let Some(i) = num_attr(lvl, "ilvl") {
                        levels.insert(i.clamp(0, 8) as u8, read_lvl(lvl));
                    }
                }
                numbering.abstracts.insert(id as u32, levels);
            } else if is(n, "num") {
                let Some(id) = num_attr(n, "numId") else {
                    continue;
                };
                let mut def = NumDef {
                    abstract_id: child(n, "abstractNumId")
                        .and_then(|a| num_attr(a, "val"))
                        .unwrap_or(-1) as u32,
                    overrides: HashMap::new(),
                };
                for o in n.children().filter(|c| is(*c, "lvlOverride")) {
                    let Some(i) = num_attr(o, "ilvl") else {
                        continue;
                    };
                    let mut lvl = child(o, "lvl").map_or(
                        LvlDef {
                            fmt: None,
                            start: None,
                        },
                        read_lvl,
                    );
                    if let Some(s) = child(o, "startOverride").and_then(|s| num_attr(s, "val")) {
                        lvl.start = Some(s.clamp(0, i64::from(u32::MAX)) as u32);
                    }
                    def.overrides.insert(i.clamp(0, 8) as u8, lvl);
                }
                numbering.nums.insert(id as u32, def);
            }
        }
        numbering
    }

    /// `None` for a bullet list, else how the list counts.
    pub(super) fn ordered(&self, num: u32, lvl: u8) -> Option<Ordered> {
        let def = self.nums.get(&num)?;
        let over = def.overrides.get(&lvl);
        let base = self
            .abstracts
            .get(&def.abstract_id)
            .and_then(|l| l.get(&lvl));
        let fmt = over
            .and_then(|o| o.fmt.as_deref())
            .or_else(|| base.and_then(|b| b.fmt.as_deref()))?;
        let start = over
            .and_then(|o| o.start)
            .or_else(|| base.and_then(|b| b.start))
            .unwrap_or(1);
        let style = match fmt {
            "bullet" | "none" => return None,
            "lowerLetter" => NumStyle::LowerAlpha,
            "upperLetter" => NumStyle::UpperAlpha,
            "lowerRoman" => NumStyle::LowerRoman,
            "upperRoman" => NumStyle::UpperRoman,
            _ => NumStyle::Decimal,
        };
        Some(Ordered { start, style })
    }
}
