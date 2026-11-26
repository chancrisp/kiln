//! Styles, list styles and the page layout, with the parent chain followed
//! to a fixed depth.

use std::collections::HashMap;

use roxmltree::{Document as Xml, Node};

use super::ns::*;
use crate::model::{Align, NumStyle, Ordered, PageSetup, Style};

/// The most `style:parent-style-name` steps that are followed up a chain.
pub(super) const MAX_STYLE_CHAIN: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(super) enum Kind {
    #[default]
    Normal,
    Quote,
    Code,
    Caption,
    Rule,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Pos {
    Normal,
    Sup,
    Sub,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Family {
    Paragraph = 0,
    Text = 1,
    Column = 2,
}

/// The character properties that a style sets. A property that the style does
/// not mention is `None`.
#[derive(Default, Clone, Copy, Debug)]
pub(super) struct TextProps {
    pub(super) bold: Option<bool>,
    pub(super) italic: Option<bool>,
    pub(super) underline: Option<bool>,
    pub(super) strike: Option<bool>,
    pub(super) smallcaps: Option<bool>,
    pub(super) mono: Option<bool>,
    pub(super) pos: Option<Pos>,
}

impl TextProps {
    /// Takes from `other` every property that this one does not set.
    fn fill(&mut self, other: &TextProps) {
        self.bold = self.bold.or(other.bold);
        self.italic = self.italic.or(other.italic);
        self.underline = self.underline.or(other.underline);
        self.strike = self.strike.or(other.strike);
        self.smallcaps = self.smallcaps.or(other.smallcaps);
        self.mono = self.mono.or(other.mono);
        self.pos = self.pos.or(other.pos);
    }

    /// Applies the properties to `style`: a property that is on sets its
    /// bit, one that is off clears it.
    pub(super) fn apply(&self, style: &mut Style) {
        let mut set = |bit: Style, on: Option<bool>| match on {
            Some(true) => style.insert(bit),
            Some(false) => style.remove(bit),
            None => {}
        };
        set(Style::BOLD, self.bold);
        set(Style::ITALIC, self.italic);
        set(Style::UNDERLINE, self.underline);
        set(Style::STRIKE, self.strike);
        set(Style::SMALLCAPS, self.smallcaps);
        if self.mono == Some(true) {
            style.insert(Style::CODE);
        }
        match self.pos {
            Some(Pos::Sup) => {
                style.insert(Style::SUP);
                style.remove(Style::SUB);
            }
            Some(Pos::Sub) => {
                style.insert(Style::SUB);
                style.remove(Style::SUP);
            }
            Some(Pos::Normal) => {
                style.remove(Style::SUP);
                style.remove(Style::SUB);
            }
            None => {}
        }
    }
}

#[derive(Default)]
struct StyleDef {
    parent: Option<String>,
    text: TextProps,
    align: Option<Align>,
    break_before: Option<bool>,
    break_after: Option<bool>,
    border_bottom: Option<bool>,
    outline: Option<u8>,
    name_heading: Option<u8>,
    name_title: bool,
    name_kind: Option<Kind>,
    column_width: Option<f32>,
}

/// One level of a list style: `None` is a bullet.
#[derive(Clone, Copy)]
struct Level {
    level: u8,
    ordered: Option<Ordered>,
}

#[derive(Default)]
pub(super) struct Styles {
    defs: [HashMap<String, StyleDef>; 3],
    lists: HashMap<String, Vec<Level>>,
}

/// What a style and the styles it is based on say, nearest first.
#[derive(Default, Debug)]
pub(super) struct Resolved {
    pub(super) heading: Option<u8>,
    pub(super) title: bool,
    pub(super) kind: Kind,
    pub(super) text: TextProps,
    pub(super) align: Option<Align>,
    pub(super) break_before: bool,
    pub(super) break_after: bool,
    pub(super) border_bottom: bool,
    pub(super) column_width: Option<f32>,
}

/// A style name with the encoded spaces (`_20_`) and every mark taken out,
/// in lower case: `Heading_20_1` gives `heading1`.
fn norm(name: &str) -> String {
    name.replace("_20_", "")
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .flat_map(char::to_lowercase)
        .collect()
}

fn name_flags(name: &str, family: Family, def: &mut StyleDef) {
    let n = norm(name);
    if family == Family::Paragraph {
        if let Some(level) = n.strip_prefix("heading").and_then(|d| d.parse::<u8>().ok()) {
            if (1..=9).contains(&level) {
                def.name_heading = Some(level);
            }
        }
    }
    match (family, n.as_str()) {
        (Family::Paragraph, "title") => {
            def.name_heading = Some(1);
            def.name_title = true;
        }
        (
            Family::Paragraph,
            "quotations" | "quotation" | "quote" | "intensequote" | "blocktext",
        ) => {
            def.name_kind = Some(Kind::Quote);
        }
        (
            Family::Paragraph,
            "preformattedtext" | "preformatted" | "sourcecode" | "code" | "codeblock",
        ) => def.name_kind = Some(Kind::Code),
        (Family::Paragraph, "caption" | "tablecaption" | "figurecaption") => {
            def.name_kind = Some(Kind::Caption);
        }
        (Family::Paragraph, "horizontalline") => def.name_kind = Some(Kind::Rule),
        (
            Family::Text,
            "sourcetext"
            | "teletype"
            | "sourcecode"
            | "code"
            | "verbatimchar"
            | "preformattedtextchar",
        ) => def.text.mono = Some(true),
        _ => {}
    }
}

/// What the name of a text style that is not defined anywhere says.
fn undefined_text_style(name: &str, def: &mut StyleDef) {
    match norm(name).as_str() {
        "strong" | "strongemphasis" => def.text.bold = Some(true),
        "emphasis" => def.text.italic = Some(true),
        "strikeout" => def.text.strike = Some(true),
        "superscript" => def.text.pos = Some(Pos::Sup),
        "subscript" => def.text.pos = Some(Pos::Sub),
        _ => {}
    }
}

fn weight_is_bold(v: &str) -> bool {
    match v {
        "bold" => true,
        "normal" => false,
        n => n.parse::<u32>().is_ok_and(|w| w >= 600),
    }
}

fn is_mono(family: &str) -> bool {
    let f = family.trim().trim_matches(['\'', '"']).to_ascii_lowercase();
    matches!(
        f.as_str(),
        "consolas"
            | "courier new"
            | "courier"
            | "lucida console"
            | "cascadia code"
            | "cascadia mono"
            | "source code pro"
            | "menlo"
            | "monaco"
            | "dejavu sans mono"
            | "liberation mono"
    )
}

fn read_text_props(n: Node<'_, '_>) -> TextProps {
    let mut t = TextProps {
        bold: attr(n, FO, "font-weight").map(weight_is_bold),
        italic: attr(n, FO, "font-style").map(|v| matches!(v, "italic" | "oblique")),
        underline: attr(n, STYLE, "text-underline-style").map(|v| v != "none"),
        strike: attr(n, STYLE, "text-line-through-style").map(|v| v != "none"),
        smallcaps: attr(n, FO, "font-variant").map(|v| v == "small-caps"),
        ..TextProps::default()
    };
    if let Some(pos) = attr(n, STYLE, "text-position") {
        let first = pos.split_whitespace().next().unwrap_or("");
        t.pos = Some(match first {
            "super" => Pos::Sup,
            "sub" => Pos::Sub,
            other => match other.trim_end_matches('%').parse::<f32>() {
                Ok(v) if v > 0.0 => Pos::Sup,
                Ok(v) if v < 0.0 => Pos::Sub,
                _ => Pos::Normal,
            },
        });
    }
    let family = attr(n, FO, "font-family").or_else(|| attr(n, STYLE, "font-name"));
    if family.is_some_and(is_mono) {
        t.mono = Some(true);
    }
    t
}

fn align_of(value: &str) -> Align {
    match value {
        "center" => Align::Center,
        "right" | "end" => Align::Right,
        "justify" => Align::Justify,
        _ => Align::Left,
    }
}

fn num_style(format: &str) -> Option<NumStyle> {
    match format {
        "" => None,
        "a" => Some(NumStyle::LowerAlpha),
        "A" => Some(NumStyle::UpperAlpha),
        "i" => Some(NumStyle::LowerRoman),
        "I" => Some(NumStyle::UpperRoman),
        _ => Some(NumStyle::Decimal),
    }
}

impl Styles {
    /// Reads every style of the two parts, `styles.xml` first so that the
    /// styles of `content.xml` replace those of the same name.
    pub(super) fn parse(parts: &[&Xml<'_>]) -> Styles {
        let mut styles = Styles::default();
        for xml in parts {
            for container in xml
                .root_element()
                .children()
                .filter(|c| is(*c, OFFICE, "styles") || is(*c, OFFICE, "automatic-styles"))
            {
                for el in container.children().filter(Node::is_element) {
                    if is(el, STYLE, "style") {
                        styles.add_style(el);
                    } else if is(el, TEXT, "list-style") {
                        styles.add_list(el);
                    }
                }
            }
        }
        styles
    }

    fn add_style(&mut self, el: Node<'_, '_>) {
        let Some(name) = attr(el, STYLE, "name") else {
            return;
        };
        let family = match attr(el, STYLE, "family") {
            Some("paragraph") => Family::Paragraph,
            Some("text") => Family::Text,
            Some("table-column") => Family::Column,
            _ => return,
        };
        let mut def = StyleDef {
            parent: attr(el, STYLE, "parent-style-name").map(str::to_string),
            outline: attr(el, STYLE, "default-outline-level").and_then(|v| v.trim().parse().ok()),
            ..StyleDef::default()
        };
        name_flags(name, family, &mut def);
        if let Some(display) = attr(el, STYLE, "display-name") {
            name_flags(display, family, &mut def);
        }
        if let Some(t) = child(el, STYLE, "text-properties") {
            let name_mono = def.text.mono;
            def.text = read_text_props(t);
            def.text.mono = def.text.mono.or(name_mono);
        }
        if let Some(p) = child(el, STYLE, "paragraph-properties") {
            def.align = attr(p, FO, "text-align").map(align_of);
            let brk = |v: &str| match v {
                "page" => Some(true),
                "auto" => Some(false),
                _ => None,
            };
            def.break_before = attr(p, FO, "break-before").and_then(brk);
            def.break_after = attr(p, FO, "break-after").and_then(brk);
            def.border_bottom = attr(p, FO, "border-bottom").map(|v| v.trim() != "none");
        }
        if let Some(c) = child(el, STYLE, "table-column-properties") {
            def.column_width = attr(c, STYLE, "column-width").and_then(length_pt);
        }
        self.defs[family as usize].insert(name.to_string(), def);
    }

    fn add_list(&mut self, el: Node<'_, '_>) {
        let Some(name) = attr(el, STYLE, "name") else {
            return;
        };
        let mut levels = Vec::new();
        for lv in el.children().filter(Node::is_element) {
            let kind = lv.tag_name().name();
            if lv.tag_name().namespace() != Some(TEXT) || !kind.starts_with("list-level-style-") {
                continue;
            }
            let Some(level) = attr(lv, TEXT, "level").and_then(|v| v.trim().parse::<u8>().ok())
            else {
                continue;
            };
            let ordered = if kind == "list-level-style-number" {
                num_style(attr(lv, STYLE, "num-format").unwrap_or("1")).map(|style| Ordered {
                    start: attr(lv, TEXT, "start-value")
                        .and_then(|v| v.trim().parse().ok())
                        .filter(|v| *v >= 1)
                        .unwrap_or(1),
                    style,
                })
            } else {
                None
            };
            levels.push(Level { level, ordered });
        }
        levels.sort_by_key(|l| l.level);
        self.lists.insert(name.to_string(), levels);
    }

    /// How the list style `name` counts at nesting `level` (from 1): `None`
    /// is a bullet. A level that the style does not give takes the nearest
    /// level above it.
    pub(super) fn list_level(&self, name: Option<&str>, level: usize) -> Option<Ordered> {
        let levels = self.lists.get(name?)?;
        let level = level.min(255) as u8;
        levels
            .iter()
            .rev()
            .find(|l| l.level <= level)
            .or_else(|| levels.first())
            .and_then(|l| l.ordered)
    }

    pub(super) fn resolve(&self, family: Family, name: &str) -> Resolved {
        let mut r = Resolved::default();
        let (mut heading_done, mut kind_done) = (false, false);
        let (mut before, mut after, mut border) = (None, None, None);
        let mut next = Some(name);
        for step in 0..MAX_STYLE_CHAIN {
            let Some(sid) = next.take() else {
                break;
            };
            let synthesized;
            let def = match self.defs[family as usize].get(sid) {
                Some(d) => {
                    next = d.parent.as_deref();
                    d
                }
                None => {
                    // A style that is not defined is read by its name.
                    let mut d = StyleDef::default();
                    name_flags(sid, family, &mut d);
                    if family == Family::Text {
                        undefined_text_style(sid, &mut d);
                    }
                    synthesized = d;
                    &synthesized
                }
            };
            if !heading_done {
                match def.outline {
                    Some(v) if (1..=9).contains(&v) => {
                        r.heading = Some(v);
                        heading_done = true;
                    }
                    _ => {
                        // A style based on Title (a subtitle) is not a title itself.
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
            r.text.fill(&def.text);
            r.align = r.align.or(def.align);
            r.column_width = r.column_width.or(def.column_width);
            before = before.or(def.break_before);
            after = after.or(def.break_after);
            border = border.or(def.border_bottom);
        }
        r.break_before = before.unwrap_or(false);
        r.break_after = after.unwrap_or(false);
        r.border_bottom = border.unwrap_or(false);
        r
    }
}

/// The page size and margins of the first master page. `parts` are the roots
/// of `styles.xml` and `content.xml`, in that order, where they exist.
pub(super) fn page_setup(styles_xml: Option<&Xml<'_>>, parts: &[&Xml<'_>]) -> Option<PageSetup> {
    let master = styles_xml?
        .root_element()
        .children()
        .find(|c| is(*c, OFFICE, "master-styles"))?
        .children()
        .find(|c| is(*c, STYLE, "master-page"))?;
    let layout_name = attr(master, STYLE, "page-layout-name")?;
    let layout = parts
        .iter()
        .flat_map(|xml| xml.root_element().children())
        .filter(|c| is(*c, OFFICE, "automatic-styles"))
        .flat_map(|c| c.children())
        .find(|c| is(*c, STYLE, "page-layout") && attr(*c, STYLE, "name") == Some(layout_name))?;
    let props = child(layout, STYLE, "page-layout-properties")?;
    let size = |name: &str| {
        attr(props, FO, name)
            .and_then(length_pt)
            .filter(|v| *v > 0.0)
    };
    let (width_pt, height_pt) = (size("page-width")?, size("page-height")?);
    let all = attr(props, FO, "margin").and_then(length_pt);
    let margin = |name: &str| {
        attr(props, FO, name)
            .and_then(length_pt)
            .or(all)
            .unwrap_or(0.0)
    };
    Some(PageSetup {
        width_pt,
        height_pt,
        margins_pt: [
            margin("margin-top"),
            margin("margin-right"),
            margin("margin-bottom"),
            margin("margin-left"),
        ],
    })
}
