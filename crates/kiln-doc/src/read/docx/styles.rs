//! Styles, with the `basedOn` chain followed to a fixed depth.

use std::collections::HashMap;

use roxmltree::{Document as Xml, Node};

use super::ooxml::{align_of, attr, child, is, is_mono_font, num_attr, switch};
use crate::model::Align;

/// The most `basedOn` steps that are followed up a style's chain.
const MAX_STYLE_CHAIN: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(super) enum Kind {
    #[default]
    Normal,
    Quote,
    Code,
    Caption,
    ListContinue,
}

#[derive(Default)]
pub(super) struct StyleDef {
    pub(super) based_on: Option<String>,
    /// The outline level from 0, or 9 for body text.
    pub(super) outline: Option<u8>,
    /// The heading level that the style's name says.
    pub(super) name_heading: Option<u8>,
    pub(super) name_title: bool,
    pub(super) name_kind: Option<Kind>,
    pub(super) bold: Option<bool>,
    pub(super) italic: Option<bool>,
    pub(super) mono: bool,
    pub(super) num_id: Option<u32>,
    pub(super) ilvl: Option<u8>,
    pub(super) align: Option<Align>,
    pub(super) page_break: Option<bool>,
}

#[derive(Default)]
pub(super) struct Styles {
    pub(super) defs: HashMap<String, StyleDef>,
    pub(super) default_para: Option<String>,
    pub(super) lang: Option<String>,
}

/// What a style and the styles it is based on say, nearest first.
#[derive(Default)]
pub(super) struct Resolved {
    pub(super) heading: Option<u8>,
    pub(super) title: bool,
    pub(super) kind: Kind,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) mono: bool,
    pub(super) num_id: Option<u32>,
    pub(super) ilvl: Option<u8>,
    pub(super) align: Option<Align>,
    pub(super) page_break: bool,
}

pub(super) fn name_flags(name: &str, def: &mut StyleDef) {
    let n: String = name
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_'))
        .flat_map(char::to_lowercase)
        .collect();
    if let Some(level) = n.strip_prefix("heading").and_then(|d| d.parse::<u8>().ok()) {
        if (1..=9).contains(&level) {
            def.name_heading = Some(level);
        }
    }
    match n.as_str() {
        "title" => {
            def.name_heading = Some(1);
            def.name_title = true;
        }
        "quote" | "intensequote" | "blocktext" => def.name_kind = Some(Kind::Quote),
        "code" | "sourcecode" | "preformattedtext" | "htmlpreformatted" | "codeblock" => {
            def.name_kind = Some(Kind::Code);
        }
        "caption" | "tablecaption" => def.name_kind = Some(Kind::Caption),
        "verbatimchar" | "codechar" | "htmlcode" => def.mono = true,
        _ if n.starts_with("listcontinue") => def.name_kind = Some(Kind::ListContinue),
        _ => {}
    }
}

impl Styles {
    pub(super) fn parse(xml: &Xml<'_>) -> Styles {
        let mut styles = Styles::default();
        let root = xml.root_element();
        if let Some(lang) = child(root, "docDefaults")
            .and_then(|d| child(d, "rPrDefault"))
            .and_then(|d| child(d, "rPr"))
            .and_then(|d| child(d, "lang"))
            .and_then(|d| attr(d, "val"))
        {
            styles.lang = Some(lang.to_string());
        }
        for s in root.children().filter(|n| is(*n, "style")) {
            let Some(id) = attr(s, "styleId") else {
                continue;
            };
            let mut def = StyleDef {
                based_on: child(s, "basedOn")
                    .and_then(|n| attr(n, "val"))
                    .map(str::to_string),
                ..StyleDef::default()
            };
            name_flags(
                child(s, "name").and_then(|n| attr(n, "val")).unwrap_or(id),
                &mut def,
            );
            if attr(s, "type") == Some("paragraph")
                && attr(s, "default").is_some_and(|d| matches!(d, "1" | "true" | "on"))
            {
                styles.default_para = Some(id.to_string());
            }
            if let Some(ppr) = child(s, "pPr") {
                let p = read_ppr(ppr);
                def.outline = p.outline;
                def.num_id = p.num_id;
                def.ilvl = p.ilvl;
                def.align = p.align;
                def.page_break = p.page_break;
            }
            if let Some(rpr) = child(s, "rPr") {
                def.bold = child(rpr, "b").map(switch);
                def.italic = child(rpr, "i").map(switch);
                def.mono |= child(rpr, "rFonts").is_some_and(is_mono_font);
            }
            styles.defs.insert(id.to_string(), def);
        }
        styles
    }

    pub(super) fn resolve(&self, id: &str) -> Resolved {
        let mut r = Resolved::default();
        let mut heading_done = false;
        let mut kind_done = false;
        let (mut bold, mut italic) = (None, None);
        let mut next: Option<String> = Some(id.to_string());
        for step in 0..MAX_STYLE_CHAIN {
            let Some(sid) = next.take() else {
                break;
            };
            let synthesized;
            let def = match self.defs.get(&sid) {
                Some(d) => d,
                None => {
                    // A style that is not defined is read by its id.
                    let mut d = StyleDef::default();
                    name_flags(&sid, &mut d);
                    synthesized = d;
                    &synthesized
                }
            };
            if !heading_done {
                match def.outline {
                    Some(v) if v <= 8 => {
                        r.heading = Some(v + 1);
                        heading_done = true;
                    }
                    Some(_) => heading_done = true,
                    None => {
                        // A style based on Title (Author, Date) is not a title itself.
                        if let Some(level) =
                            def.name_heading.filter(|_| !def.name_title || step == 0)
                        {
                            r.heading = Some(level);
                            r.title = def.name_title;
                            heading_done = true;
                        }
                    }
                }
            }
            if !kind_done {
                if let Some(k) = def.name_kind {
                    r.kind = k;
                    kind_done = true;
                }
            }
            bold = bold.or(def.bold);
            italic = italic.or(def.italic);
            r.mono |= def.mono;
            r.num_id = r.num_id.or(def.num_id);
            r.ilvl = r.ilvl.or(def.ilvl);
            r.align = r.align.or(def.align);
            r.page_break |= def.page_break.unwrap_or(false);
            next = def.based_on.clone();
        }
        r.bold = bold.unwrap_or(false);
        r.italic = italic.unwrap_or(false);
        r
    }
}

/// The paragraph properties that styles and paragraphs share.
#[derive(Default)]
pub(super) struct Ppr {
    pub(super) outline: Option<u8>,
    pub(super) num_id: Option<u32>,
    pub(super) ilvl: Option<u8>,
    pub(super) align: Option<Align>,
    pub(super) page_break: Option<bool>,
    pub(super) border: bool,
}

pub(super) fn read_ppr(ppr: Node<'_, '_>) -> Ppr {
    let mut p = Ppr::default();
    if let Some(n) = child(ppr, "outlineLvl") {
        p.outline = num_attr(n, "val").map(|v| v.clamp(0, 9) as u8);
    }
    if let Some(num) = child(ppr, "numPr") {
        p.num_id = child(num, "numId")
            .and_then(|n| num_attr(n, "val"))
            .map(|v| v.clamp(0, i64::from(u32::MAX)) as u32);
        p.ilvl = child(num, "ilvl")
            .and_then(|n| num_attr(n, "val"))
            .map(|v| v.clamp(0, 8) as u8);
    }
    p.align = child(ppr, "jc").and_then(|n| attr(n, "val")).map(align_of);
    p.page_break = child(ppr, "pageBreakBefore").map(switch);
    p.border = child(ppr, "pBdr")
        .is_some_and(|b| child(b, "bottom").is_some() || child(b, "top").is_some());
    p
}
