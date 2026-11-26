//! What the font table, the style sheet and the list tables define, and the
//! state that a group carries.

use crate::model::{Align, NumStyle, Ordered, Style};

/// What the text of a group is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Dest {
    /// The body of the document.
    Body,
    /// Anything that is not read.
    Skip,
    FontTable,
    FontEntry,
    StyleSheet,
    StyleEntry,
    ListTable,
    List,
    ListLevel,
    OverrideTable,
    Override,
    Info,
    Title,
    Author,
    Created,
    Pict,
    PictProp,
    SpName,
    SpValue,
    FieldInst,
    /// The shown result of a field. Its text is body text.
    FieldRslt,
    Bookmark,
    /// The `\pn` group of a legacy list paragraph.
    Pn,
    /// The `\pntext` group: the marker that Word wrote for the paragraph.
    PnText,
}

/// A legacy list paragraph (`\pn` and `\pntext`), as far as it is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pn {
    /// A bullet list.
    pub(super) bullet: bool,
    pub(super) style: NumStyle,
    pub(super) start: u32,
    /// The nesting level, from 0.
    pub(super) level: u8,
}

impl Default for Pn {
    fn default() -> Self {
        Pn {
            bullet: false,
            style: NumStyle::Decimal,
            start: 1,
            level: 0,
        }
    }
}

impl Pn {
    /// What the list is: `None` for bullets.
    pub(super) fn ordered(&self) -> Option<Ordered> {
        (!self.bullet).then_some(Ordered {
            start: self.start,
            style: self.style,
        })
    }

    /// A list that only a `\pntext` marker shows: a marker that starts with
    /// a number is a numbered list that starts at it, anything else is a
    /// bullet.
    pub(super) fn from_marker(marker: &str) -> Pn {
        let digits: String = marker
            .trim()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        match digits.parse::<u32>() {
            Ok(n) => Pn {
                start: n,
                ..Pn::default()
            },
            Err(_) => Pn {
                bullet: true,
                ..Pn::default()
            },
        }
    }
}

impl Dest {
    /// Whether the text of the group is document text.
    pub(super) fn is_body(self) -> bool {
        matches!(self, Dest::Body | Dest::FieldRslt)
    }
}

/// The formatting that a group holds. A group starts with its parent's and
/// gives it back when it ends.
#[derive(Debug, Clone, Copy)]
pub(super) struct Gs {
    pub(super) dest: Dest,
    /// The group's own word set `dest`, so the group's end finishes it.
    pub(super) owner: bool,
    /// The group opened a note.
    pub(super) ctx_pushed: bool,
    /// The group is a `\field`.
    pub(super) field: bool,
    pub(super) style: Style,
    pub(super) font: i32,
    /// A character style that says code.
    pub(super) mono: bool,
    pub(super) uc: u32,
    pub(super) hidden: bool,
    /// Inside the shown text of a hyperlink.
    pub(super) in_link: bool,
    pub(super) align: Align,
    /// The paragraph style, or -1.
    pub(super) pstyle: i32,
    pub(super) outline: Option<u8>,
    pub(super) ls: i32,
    pub(super) ilvl: u8,
    pub(super) intbl: bool,
    pub(super) rule: bool,
    pub(super) page_before: bool,
}

impl Gs {
    pub(super) fn root(deff: i32) -> Gs {
        Gs {
            dest: Dest::Body,
            owner: false,
            ctx_pushed: false,
            field: false,
            style: Style::empty(),
            font: deff,
            mono: false,
            uc: 1,
            hidden: false,
            in_link: false,
            align: Align::Left,
            pstyle: -1,
            outline: None,
            ls: 0,
            ilvl: 0,
            intbl: false,
            rule: false,
            page_before: false,
        }
    }

    /// Back to the default paragraph.
    pub(super) fn pard(&mut self) {
        self.align = Align::Left;
        self.pstyle = -1;
        self.outline = None;
        self.ls = 0;
        self.ilvl = 0;
        self.intbl = false;
        self.rule = false;
        self.page_before = false;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Kind {
    #[default]
    Normal,
    Quote,
    Code,
    Caption,
    ListContinue,
}

#[derive(Debug, Default)]
pub(super) struct FontDef {
    pub(super) name: String,
    pub(super) charset: Option<i32>,
    pub(super) cpg: Option<u32>,
}

impl FontDef {
    /// The code page of the font's `\'hh` bytes, when it has one of its own.
    pub(super) fn code_page(&self) -> Option<u32> {
        if let Some(cp) = self.cpg {
            return Some(cp);
        }
        match self.charset? {
            128 => Some(932),
            129 => Some(949),
            134 => Some(936),
            136 => Some(950),
            161 => Some(1253),
            162 => Some(1254),
            163 => Some(1258),
            177 => Some(1255),
            178 => Some(1256),
            186 => Some(1257),
            204 => Some(1251),
            222 => Some(874),
            238 => Some(1250),
            _ => None,
        }
    }

    /// Whether the font is one that code is set in.
    pub(super) fn is_mono(&self) -> bool {
        matches!(
            self.name.trim().to_ascii_lowercase().as_str(),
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
}

/// A style of the style sheet.
#[derive(Debug, Default)]
pub(super) struct StyleDef {
    pub(super) name: String,
    pub(super) based_on: Option<i32>,
    pub(super) outline: Option<u8>,
    /// The heading level that the name says.
    pub(super) name_heading: Option<u8>,
    pub(super) name_title: bool,
    pub(super) kind: Kind,
    pub(super) mono: bool,
}

impl StyleDef {
    /// Reads what the style's name says.
    pub(super) fn set_name(&mut self, name: &str) {
        self.name = name.trim().to_string();
        let n: String = self
            .name
            .chars()
            .filter(|c| !matches!(c, ' ' | '-' | '_'))
            .flat_map(char::to_lowercase)
            .collect();
        if let Some(level) = n.strip_prefix("heading").and_then(|d| d.parse::<u8>().ok()) {
            if (1..=9).contains(&level) {
                self.name_heading = Some(level);
            }
        }
        match n.as_str() {
            "title" => {
                self.name_heading = Some(1);
                self.name_title = true;
            }
            "quote" | "intensequote" | "blocktext" => self.kind = Kind::Quote,
            "code" | "sourcecode" | "preformattedtext" | "htmlpreformatted" | "codeblock" => {
                self.kind = Kind::Code;
            }
            "caption" | "tablecaption" => self.kind = Kind::Caption,
            "verbatimchar" | "codechar" | "htmlcode" => self.mono = true,
            _ if n.starts_with("listcontinue") => self.kind = Kind::ListContinue,
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Level {
    pub(super) nfc: i32,
    pub(super) start: i32,
}

impl Default for Level {
    fn default() -> Self {
        Level { nfc: 0, start: 1 }
    }
}

/// A list of the list table.
#[derive(Debug, Default)]
pub(super) struct ListDef {
    pub(super) levels: Vec<Level>,
}

impl ListDef {
    /// How a level counts: `None` for a bullet. `Some(None)` is a level
    /// without any marker, which is not a list.
    pub(super) fn ordered(&self, ilvl: u8) -> Option<Option<Ordered>> {
        let level = self
            .levels
            .get(usize::from(ilvl))
            .copied()
            .unwrap_or_default();
        let style = match level.nfc {
            23 => return Some(None),
            255 => return None,
            1 => NumStyle::UpperRoman,
            2 => NumStyle::LowerRoman,
            3 => NumStyle::UpperAlpha,
            4 => NumStyle::LowerAlpha,
            _ => NumStyle::Decimal,
        };
        Some(Some(Ordered {
            start: level.start.max(0) as u32,
            style,
        }))
    }
}
