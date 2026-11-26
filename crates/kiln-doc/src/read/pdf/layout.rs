//! The second stage: characters to lines, and lines to headings, list items
//! and paragraphs, each with where it sits on its page. Every test here is a
//! guess from the page's look, so each is cautious: a line that is not
//! clearly part of something stays a paragraph of its own, which is what the
//! text-only reading gives.

use std::collections::HashMap;

use super::collect::{Glyph, Page};
use super::{real_bullet_char, real_bullets};
use crate::model::{NumStyle, Style};

/// How a run of text looks: its style, font, size, colour and link.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Look {
    pub style: Style,
    /// An index into the collector's fonts.
    pub font: u16,
    /// The size in tenths of a point.
    pub size: u16,
    /// 0xRRGGBB.
    pub color: u32,
    /// The link, plus one, or 0.
    pub link: u16,
    /// The baseline in tenths of a point while a line is made; 0 after.
    pub y: i32,
    /// The colour of a box drawn behind the text, as 0xRRGGBB, with the box
    /// counted in the top byte.
    pub shade: Option<u32>,
    /// Room added after each character, in tenths of a point.
    pub track: i16,
}

/// Runs of text, each in one look.
pub(super) type Runs = Vec<(String, Look)>;

/// One line of a page.
#[derive(Debug, Clone)]
pub(super) struct Line {
    pub page: usize,
    pub x0: f32,
    pub x1: f32,
    /// The baseline, from the top of the page.
    pub y: f32,
    /// The size most of the line's characters are drawn at.
    pub size: f32,
    /// Where the line's second word starts: the text of a list item.
    pub second_x: f32,
    /// How wide the line's first word is.
    pub first_word: f32,
    /// The text, with a tab between pieces that a wide gap parts.
    pub runs: Runs,
    /// Characters, not counting spaces.
    pub chars: usize,
    /// Whether every character is bold.
    pub bold_all: bool,
    /// Whether the line has a gap in it as wide as a table's columns have.
    pub row: bool,
    /// Whether the line is two or more long pieces side by side.
    pub prose_row: bool,
    /// The left and right of each piece, and its characters.
    pub pieces: Vec<(f32, f32, usize)>,
    /// The byte of the text each piece starts at.
    pub starts: Vec<usize>,
    /// The line parted at narrower gaps, as a table's cells may be.
    pub cells: Vec<Piece>,
    /// Whether every character is drawn invisibly.
    pub hidden: bool,
    /// The left and right of the column the line is in, on a page of columns.
    pub frame: Option<(f32, f32)>,
    /// The column: 0 on a page of one, else 1 for the left and 2 for the right.
    pub col: u8,
    /// The gap between the columns.
    pub gap: f32,
}

impl Line {
    pub fn text(&self) -> String {
        self.runs.iter().map(|(t, _)| t.as_str()).collect()
    }
}

/// A gap wider than this many sizes is a column's, not a space.
const ROW_GAP: f32 = 2.0;
/// Most different sizes or baselines that one line keeps a count of, so a
/// line of characters that are each another size takes the same time as any.
const MAX_SIZES_PER_LINE: usize = 16;
/// Most pieces one line is parted into.
const MAX_PIECES: usize = 64;
/// A piece of a line at least this many characters long is prose.
const PROSE_PIECE: usize = 20;
/// Indents this close (in points) are the same indent.
pub(super) const SAME_INDENT: f32 = 6.0;

pub(super) fn push_text(runs: &mut Runs, text: &str, look: Look) {
    if text.is_empty() {
        return;
    }
    match runs.last_mut() {
        Some((t, l)) if *l == look => t.push_str(text),
        _ => runs.push((text.to_owned(), look)),
    }
}

fn ends_with_space(runs: &Runs) -> bool {
    runs.last().is_some_and(|(t, _)| t.ends_with([' ', '\t']))
}

/// The look a space between `a` and `b` takes: `a`'s, with only the styles
/// both have.
fn space_look(a: Look, b: Look) -> Look {
    let mut style = a.style;
    if a.style != b.style {
        style = Style::empty();
    }
    let mut look = a;
    look.style = style;
    if a.link != b.link {
        look.link = 0;
    }
    // A space between two boxes drawn behind text is in neither.
    if a.shade != b.shade {
        look.shade = None;
    }
    look
}

struct Cur {
    end: f32,
    /// The right of the last character that is not a space.
    ink: f32,
    x0: f32,
    y: f32,
    size: f32,
    runs: Runs,
    /// The length of the text in `runs`, in bytes.
    len: usize,
    sizes: Vec<(i32, usize)>,
    ys: Vec<(i32, i32, usize)>,
    chars: usize,
    bold: usize,
    hidden: usize,
    second_x: Option<f32>,
    first_word: Option<f32>,
    pieces: Vec<Piece>,
    cells: Vec<Piece>,
    piece_x0: f32,
    piece_start: usize,
    piece: usize,
    cell_x0: f32,
    cell_start: usize,
    cell: usize,
    gaps: usize,
    last_look: Look,
}

/// A piece of a line: its left and right, its characters, and the byte its
/// text starts at.
pub(super) type Piece = (f32, f32, usize, usize);

impl Cur {
    fn push(&mut self, text: &str, look: Look) {
        self.len += text.len();
        push_text(&mut self.runs, text, look);
    }

    fn space(&mut self, look: Look) {
        self.space_tracked(look, None);
    }

    /// A space, with `track` the room after it when it stands for a gap
    /// wider than a space.
    fn space_tracked(&mut self, look: Look, track: Option<i16>) {
        if self.chars > 0 && !ends_with_space(&self.runs) {
            if self.first_word.is_none() {
                self.first_word = Some(self.ink - self.x0);
            }
            let mut l = space_look(self.last_look, look);
            if let Some(t) = track {
                l.track = t;
            }
            self.push(" ", l);
        }
    }

    fn finish(mut self, page: usize) -> Option<Line> {
        if self.chars == 0 {
            return None;
        }
        self.pieces
            .push((self.piece_x0, self.ink, self.piece, self.piece_start));
        self.cells
            .push((self.cell_x0, self.ink, self.cell, self.cell_start));
        let size = self
            .sizes
            .iter()
            .max_by_key(|(_, n)| *n)
            .map_or(self.size, |(s, _)| *s as f32 / 10.0);
        let key = (size * 10.0).round() as i32;
        // The baseline of the line's main size; a smaller run above it is
        // raised, one below it lowered.
        let base = self
            .ys
            .iter()
            .filter(|(_, s, _)| (*s - key).abs() <= 5)
            .max_by_key(|(_, _, n)| *n)
            .or_else(|| self.ys.iter().max_by_key(|(_, _, n)| *n))
            .map_or((self.y * 10.0).round() as i32, |(y, _, _)| *y);
        let mut runs: Runs = Vec::with_capacity(self.runs.len());
        for (t, mut l) in std::mem::take(&mut self.runs) {
            let rise = (base - l.y) as f32 / 10.0;
            let small = f32::from(l.size) <= 0.85 * size * 10.0;
            // A raised or lowered run is set at the line's size: a word
            // processor makes superscript and subscript smaller itself.
            if small && rise > 0.2 * size {
                l.style.insert(Style::SUP);
                l.size = (size * 10.0).round().clamp(0.0, 65_535.0) as u16;
            } else if small && rise < -0.08 * size {
                l.style.insert(Style::SUB);
                l.size = (size * 10.0).round().clamp(0.0, 65_535.0) as u16;
            }
            l.y = 0;
            push_text(&mut runs, &t, l);
        }
        // A list marker, or a number before a heading, set off by a tab is
        // not a column of a table.
        let first_piece: String = runs
            .iter()
            .map(|(t, _)| t.as_str())
            .collect::<String>()
            .split('\t')
            .next()
            .unwrap_or("")
            .trim()
            .to_owned();
        if self.pieces.len() == 2 && self.pieces[0].2 <= 4 && is_marker(&first_piece) {
            self.gaps = 0;
            if let Some((t, _)) = runs.iter_mut().find(|(t, _)| t.contains('\t')) {
                *t = t.replacen('\t', " ", 1);
            }
        }
        let prose = self.pieces.iter().filter(|p| p.2 >= PROSE_PIECE).count() >= 2;
        // Bullets of the Symbol font, made real: each is three bytes, as is
        // the bullet it becomes, so the pieces' offsets hold.
        if let Some((first, _)) = runs.first_mut() {
            *first = real_bullets(first);
        }
        for (t, _) in &mut runs {
            if t.contains('\u{f0b7}') {
                *t = t.replace('\u{f0b7}', "\u{2022}");
            }
        }
        Some(Line {
            page,
            x0: self.x0,
            x1: self.ink,
            y: base as f32 / 10.0,
            size,
            second_x: self.second_x.unwrap_or(self.x0),
            first_word: self.first_word.unwrap_or(self.ink - self.x0),
            runs,
            chars: self.chars,
            bold_all: self.bold == self.chars,
            row: self.gaps > 0,
            prose_row: prose,
            pieces: self.pieces.iter().map(|p| (p.0, p.1, p.2)).collect(),
            starts: self.pieces.iter().map(|p| p.3).collect(),
            cells: self.cells,
            hidden: self.hidden == self.chars,
            frame: None,
            col: 0,
            gap: 0.0,
        })
    }
}

/// Whether `text` is a list marker or a section number: a bullet, `1.`,
/// `a)`, `(3)`, `1.2`.
fn is_marker(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if chars.as_str().is_empty() && !first.is_alphanumeric() {
        return true;
    }
    let trimmed = text.trim_start_matches('(');
    trimmed.ends_with(['.', ')'])
        || (trimmed.contains('.') && trimmed.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

fn look_of(g: &Glyph) -> Look {
    Look {
        style: g.style,
        font: g.font,
        size: (g.size * 10.0).round().clamp(0.0, 65_535.0) as u16,
        color: g.color,
        link: g.link,
        y: (g.y * 10.0).round() as i32,
        shade: g.shade,
        track: 0,
    }
}

/// A gap wider than this many sizes parts the cells of a table.
const CELL_GAP: f32 = 0.9;

/// The usual gap between the letters of a line that is set letter-spaced, or
/// 0 for one that is not (half its letters or more apart by more than a
/// twentieth of their size), and whether most gaps are near it: letter
/// spacing set on purpose, not widths the file gives wrong.
fn letter_gaps(page: &Page, line: &[usize]) -> (f32, bool) {
    let mut gaps: Vec<f32> = Vec::new();
    let mut prev: Option<&Glyph> = None;
    for &i in line {
        let g = &page.glyphs[i];
        let blank = page
            .text_of(g)
            .chars()
            .all(|c| c == ' ' || c == '\u{a0}' || c.is_control());
        if blank {
            prev = None;
            continue;
        }
        if let Some(p) = prev {
            gaps.push(g.x - (p.x + p.advance));
        }
        prev = Some(g);
    }
    if gaps.len() < 5 {
        return (0.0, false);
    }
    gaps.sort_by(f32::total_cmp);
    let median = gaps[gaps.len() / 2];
    let size = page.glyphs[line[0]].size.max(0.1);
    let (low, high) = (gaps[gaps.len() / 4], gaps[gaps.len() * 3 / 4]);
    let steady = low >= 0.5 * median && high <= 1.5 * median;
    if median > 0.05 * size && median < 1.0 * size {
        (median, steady)
    } else {
        (0.0, false)
    }
}

/// The lines of the characters `glyphs` (indices into `page.glyphs`), in the
/// order the file draws them.
pub(super) fn lines_of(page: &Page, index: usize, glyphs: &[usize]) -> Vec<Line> {
    // Which characters make each line.
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let (mut end, mut y, mut size) = (0.0f32, 0.0f32, 0.0f32);
    for &i in glyphs {
        let g = &page.glyphs[i];
        if page.text_of(g).chars().all(char::is_control) {
            continue;
        }
        let new_line = groups.is_empty() || {
            let s = g.size.max(size);
            (g.y - y).abs() > 0.45 * s || g.x < end - 0.5 * s
        };
        if new_line {
            groups.push(Vec::new());
            y = g.y;
        }
        if let Some(group) = groups.last_mut() {
            group.push(i);
        }
        end = g.x + g.advance;
        size = g.size;
    }
    groups
        .iter()
        .filter_map(|group| line_of(page, index, group))
        .collect()
}

/// How wide a space is in the font `font` at `size`, from the characters of a
/// line: in a font whose characters are all as wide, as wide as they are.
fn space_width(page: &Page, group: &[usize], font: u16, size: f32) -> f32 {
    let (mut lo, mut hi, mut n) = (f32::MAX, f32::MIN, 0);
    for &i in group {
        let g = &page.glyphs[i];
        let chars = page.text_of(g).chars().count();
        if g.font != font || chars != 1 || (g.size - size).abs() > 0.1 {
            continue;
        }
        lo = lo.min(g.advance);
        hi = hi.max(g.advance);
        n += 1;
    }
    if n >= 3 && hi - lo <= 0.02 * size {
        hi
    } else {
        0.28 * size
    }
}

/// Most spaces a gap in fixed-width text is kept as.
const MAX_MONO_SPACES: usize = 64;

/// How far each character of the font `font` at `size` advances, when the
/// line shows it sets every character as wide: fixed-width text, whose
/// columns are made with runs of spaces. In a font the file does not say is
/// fixed-width, digits alone are as wide in most fonts, so letters or signs
/// of two kinds or more must be among them.
fn mono_pitch(page: &Page, group: &[usize], font: u16, size: f32) -> Option<f32> {
    let (mut lo, mut hi, mut n) = (f32::MAX, f32::MIN, 0);
    let mut seen: Vec<char> = Vec::new();
    let mut said = true;
    for &i in group {
        let g = &page.glyphs[i];
        let mut chars = page.text_of(g).chars();
        let (Some(ch), None) = (chars.next(), chars.next()) else {
            continue;
        };
        if g.font != font || (g.size - size).abs() > 0.1 || ch == ' ' || ch.is_control() {
            continue;
        }
        lo = lo.min(g.advance);
        hi = hi.max(g.advance);
        n += 1;
        said &= g.mono;
        if seen.len() < 16 && !seen.contains(&ch) {
            seen.push(ch);
        }
    }
    let others = seen.iter().filter(|c| !c.is_ascii_digit()).count();
    let steady = n >= 3 && hi > 0.3 * size && hi - lo <= 0.02 * size;
    let shown = n >= 8 && seen.len() >= 5 && others >= 2;
    (steady && (said || shown)).then_some(hi)
}

fn line_of(page: &Page, index: usize, group: &[usize]) -> Option<Line> {
    let (spacing, steady) = letter_gaps(page, group);
    // A line spaced out evenly keeps its spacing.
    let track = if spacing > 0.0 && steady {
        (spacing * 10.0).round().clamp(0.0, 600.0) as i16
    } else {
        0
    };
    let first = &page.glyphs[*group.first()?];
    // The pitch of each fixed-width font and size of the line, worked out
    // once.
    let mut pitches: Vec<(u16, i32, Option<f32>)> = Vec::new();
    let mut c = Cur {
        end: first.x,
        ink: first.x,
        x0: first.x,
        y: first.y,
        size: first.size,
        runs: Vec::new(),
        len: 0,
        sizes: Vec::new(),
        ys: Vec::new(),
        chars: 0,
        bold: 0,
        hidden: 0,
        second_x: None,
        first_word: None,
        pieces: Vec::new(),
        cells: Vec::new(),
        piece_x0: first.x,
        piece_start: 0,
        piece: 0,
        cell_x0: first.x,
        cell_start: 0,
        cell: 0,
        gaps: 0,
        last_look: look_of(first),
    };
    for &i in group {
        let g = &page.glyphs[i];
        let tabbed;
        let mut text = page.text_of(g);
        if text.contains('\t') {
            tabbed = text.replace('\t', " ");
            text = &tabbed;
        }
        let mut look = look_of(g);
        look.track = track;
        // Spaces drawn as characters part words no less than a gap does:
        // the gap is from the last character that is not one.
        let gap = if c.chars >= 1 {
            g.x - c.ink.max(c.x0)
        } else {
            g.x - c.end
        };
        let blank = text
            .chars()
            .all(|ch| ch == ' ' || ch == '\u{a0}' || ch.is_control());
        if blank {
            c.space(look);
        } else {
            // Spaces drawn before the first character are not part of the
            // line: it starts where its text does.
            if c.chars == 0 {
                c.x0 = g.x;
                c.ink = g.x;
                c.piece_x0 = g.x;
                c.cell_x0 = g.x;
            }
            let wide = gap - spacing;
            if c.chars >= 1 && wide > ROW_GAP * g.size.max(c.size) && c.pieces.len() < MAX_PIECES {
                // A gap as wide as a table's columns: a tab between pieces.
                c.gaps += 1;
                c.pieces.push((c.piece_x0, c.ink, c.piece, c.piece_start));
                c.piece = 0;
                c.piece_x0 = g.x;
                while let Some((t, _)) = c.runs.last_mut() {
                    if t.ends_with(' ') {
                        t.pop();
                        c.len -= 1;
                        if t.is_empty() {
                            c.runs.pop();
                        }
                    } else {
                        break;
                    }
                }
                if c.first_word.is_none() {
                    c.first_word = Some(c.ink - c.x0);
                }
                c.push("\t", space_look(c.last_look, look));
                c.piece_start = c.len;
            } else if (g.word_start && wide > 0.1 * g.size) || wide > 0.3 * g.size {
                // The gap between two boxes drawn behind words, such as
                // tags, keeps its width.
                let boxes = c.last_look.shade != look.shade
                    && (c.last_look.shade.is_some() || look.shade.is_some());
                let wider = boxes.then(|| {
                    let natural = space_width(page, group, look.font, g.size);
                    ((gap - natural) * 10.0).round().clamp(0.0, 600.0) as i16
                });
                c.space_tracked(look, wider.filter(|t| *t > 0));
                // Fixed-width text keeps as many spaces as the gap holds, so
                // its columns stay where they are.
                let key = (g.size * 10.0).round() as i32;
                // Past the fonts and sizes a line keeps, text is not taken
                // for fixed-width, so a line is read once for each.
                let pitch = match pitches.iter().find(|p| p.0 == look.font && p.1 == key) {
                    Some(p) => p.2,
                    None if pitches.len() < MAX_SIZES_PER_LINE => {
                        let p = mono_pitch(page, group, look.font, g.size);
                        pitches.push((look.font, key, p));
                        p
                    }
                    None => None,
                };
                if let Some(p) = pitch.filter(|_| track == 0 && !boxes) {
                    let want = ((gap / p).round() as usize).clamp(1, MAX_MONO_SPACES);
                    let have = c
                        .runs
                        .last()
                        .map_or(0, |(t, _)| t.len() - t.trim_end_matches(' ').len());
                    if want > have && ends_with_space(&c.runs) {
                        let l = c.runs.last().map_or(look, |r| r.1);
                        c.push(&" ".repeat(want - have), l);
                    }
                }
            }
            if c.chars >= 1 && wide > CELL_GAP * g.size.max(c.size) && c.cells.len() < MAX_PIECES {
                c.cells.push((c.cell_x0, c.ink, c.cell, c.cell_start));
                c.cell = 0;
                c.cell_x0 = g.x;
                c.cell_start = c.len;
            }
            if c.second_x.is_none() && ends_with_space(&c.runs) {
                c.second_x = Some(g.x);
            }
            let clean: String = text
                .chars()
                .filter(|ch| !ch.is_control())
                .map(|ch| if ch == '\u{a0}' { ' ' } else { ch })
                .collect();
            c.push(&clean, look);
            let n = clean.chars().count();
            c.chars += n;
            c.piece += n;
            c.cell += n;
            if g.style.contains(Style::BOLD) {
                c.bold += n;
            }
            if g.hidden {
                c.hidden += n;
            }
            let key = (g.size * 10.0).round() as i32;
            if let Some((_, count)) = c.sizes.iter_mut().find(|(k, _)| *k == key) {
                *count += n;
            } else if c.sizes.len() < MAX_SIZES_PER_LINE {
                c.sizes.push((key, n));
            }
            if let Some((_, _, count)) = c.ys.iter_mut().find(|(y, s, _)| *y == look.y && *s == key)
            {
                *count += n;
            } else if c.ys.len() < MAX_SIZES_PER_LINE {
                c.ys.push((look.y, key, n));
            }
            c.last_look = look;
            c.ink = c.ink.max(g.x + g.advance);
        }
        c.end = g.x + g.advance;
        c.size = g.size;
    }
    c.finish(index)
}

/// What a line is, once the page has been looked at as a whole.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Kind {
    Body,
    /// A heading, with its size in tenths of a point (0 for a bold line at the
    /// body size).
    Heading(i32),
    Item {
        ordered: Option<(u32, NumStyle)>,
        bullet: Option<char>,
    },
}

/// A line with what it is and its text without a list marker.
pub(super) struct Tagged {
    pub line: Line,
    pub kind: Kind,
    /// The line's text, without the marker of a list item.
    pub runs: Runs,
    /// A line that is never joined to another: it comes from a page that is
    /// read as plain text.
    pub solo: bool,
}

/// The statistics of a document's body text.
pub(super) struct Body {
    pub size: f32,
    pub pitch: f32,
}

impl Body {
    /// The most common size of text, in points, and the usual distance from
    /// one baseline to the next.
    pub fn of(lines: &[Line]) -> Option<Body> {
        let mut sizes: HashMap<i32, usize> = HashMap::new();
        for l in lines {
            *sizes.entry((l.size * 10.0).round() as i32).or_default() += l.chars;
        }
        let (size, _) = sizes.into_iter().max_by_key(|&(s, n)| (n, -s))?;
        let size = size as f32 / 10.0;
        if size < 1.0 {
            return None;
        }
        let mut pitches: Vec<f32> = lines
            .windows(2)
            .filter(|w| {
                let (a, b) = (&w[0], &w[1]);
                a.page == b.page
                    && (a.size - size).abs() < 0.5
                    && (b.size - size).abs() < 0.5
                    && b.y > a.y
                    && b.y - a.y < 2.2 * size
            })
            .map(|w| w[1].y - w[0].y)
            .collect();
        pitches.sort_by(f32::total_cmp);
        let pitch = pitches
            .get(pitches.len() / 2)
            .copied()
            .unwrap_or(size * 1.2);
        Some(Body { size, pitch })
    }

    /// Which of bold and italic more than 60 % of the body text has: a font
    /// that is misread, or a document set in it, not emphasis.
    pub fn everywhere(&self, lines: &[Line]) -> Style {
        let (mut total, mut bold, mut italic) = (0usize, 0usize, 0usize);
        for l in lines.iter().filter(|l| (l.size - self.size).abs() < 0.5) {
            for (t, s) in &l.runs {
                let n = t.chars().filter(|c| *c != ' ').count();
                total += n;
                if s.style.contains(Style::BOLD) {
                    bold += n;
                }
                if s.style.contains(Style::ITALIC) {
                    italic += n;
                }
            }
        }
        let mut out = Style::empty();
        if total > 0 && bold * 10 > total * 6 {
            out.insert(Style::BOLD);
        }
        if total > 0 && italic * 10 > total * 6 {
            out.insert(Style::ITALIC);
        }
        out
    }
}

/// The bullets that a plain line may start with and still be a list item.
const PLAIN_BULLETS: &str =
    "\u{2022}\u{2023}\u{25E6}\u{25AA}\u{25CF}\u{25A0}\u{25CB}\u{25AB}\u{2043}";
/// More bullets that a line of a page that is read for its structure may start with.
const MORE_BULLETS: &str = "\u{27A2}\u{2713}\u{2714}\u{2756}\u{25A1}\u{00B7}\u{2013}-*o";

/// The marker a list item starts with, and the text after it. `Some` only
/// when a space follows the marker.
pub(super) fn marker(text: &str, plain_only: bool) -> Option<(Option<(u32, NumStyle)>, &str)> {
    let first = text.chars().next()?;
    let rest = &text[first.len_utf8()..];
    let after = rest.strip_prefix(' ').or_else(|| rest.strip_prefix('\t'));
    if let Some(item) = after {
        let bullet = PLAIN_BULLETS.contains(first)
            || (!plain_only
                && ((MORE_BULLETS.contains(first) && (first != 'o' || rest.starts_with('\t')))
                    || real_bullet_char(first).is_some()));
        if bullet {
            return Some((None, item.trim_start()));
        }
    }
    if plain_only {
        return None;
    }
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    if (1..=3).contains(&digits) {
        let n: u32 = text[..digits].parse().ok()?;
        let tail = &text[digits..];
        for end in [". ", ") ", ".\t", ")\t"] {
            if let Some(item) = tail.strip_prefix(end) {
                return Some((Some((n, NumStyle::Decimal)), item.trim_start()));
            }
        }
    }
    if let Some(inner) = text.strip_prefix('(') {
        let digits = inner.chars().take_while(char::is_ascii_digit).count();
        if (1..=3).contains(&digits) {
            if let Some(item) = inner[digits..]
                .strip_prefix(") ")
                .or_else(|| inner[digits..].strip_prefix(")\t"))
            {
                let n: u32 = inner[..digits].parse().ok()?;
                return Some((Some((n, NumStyle::Decimal)), item.trim_start()));
            }
        }
    }
    if first.is_ascii_alphabetic() {
        if let Some(item) = rest.strip_prefix(") ").or_else(|| rest.strip_prefix(")\t")) {
            let n = (first.to_ascii_lowercase() as u32) - ('a' as u32) + 1;
            let style = if first.is_ascii_lowercase() {
                NumStyle::LowerAlpha
            } else {
                NumStyle::UpperAlpha
            };
            return Some((Some((n, style)), item.trim_start()));
        }
    }
    None
}

/// `runs` with the first `skip` bytes of its text removed, and the spaces that
/// follow.
fn without_prefix(runs: &Runs, skip: usize) -> Runs {
    let mut out: Runs = Vec::new();
    let mut left = skip;
    for (text, look) in runs {
        if left >= text.len() {
            left -= text.len();
            continue;
        }
        let rest = &text[left..];
        left = 0;
        let rest = if out.is_empty() {
            rest.trim_start()
        } else {
            rest
        };
        push_text(&mut out, rest, *look);
    }
    out
}

/// Where the dots of a line of a table of contents are, in bytes: four dots
/// or more, spaced or not, then the page number at the end of the line.
pub(super) fn leader_dots(text: &str) -> Option<std::ops::Range<usize>> {
    let t = text.trim_end();
    let number = t.rsplit(' ').next().filter(|n| {
        !n.is_empty() && n.len() <= 6 && (n.chars().all(|c| c.is_ascii_digit()) || is_roman_word(n))
    });
    let before = match number {
        Some(n) => &t[..t.len() - n.len()],
        None => {
            // The number may touch the dots: `Preface.....vii`.
            let digits = t.trim_end_matches(|c: char| c.is_ascii_digit());
            if digits.len() == t.len() {
                return None;
            }
            digits
        }
    };
    // The tab takes the spaces on each side of the dots too.
    let end = before.len();
    let mut start = end;
    let mut dots = 0;
    for (i, c) in before.char_indices().rev() {
        match c {
            '.' | '\u{2026}' => {
                dots += if c == '.' { 1 } else { 3 };
                start = i;
            }
            ' ' | '\u{a0}' => {}
            _ => break,
        }
    }
    let start = before[..start].trim_end_matches([' ', '\u{a0}']).len();
    (dots >= 4 && start > 0).then_some(start..end)
}

fn is_roman_word(w: &str) -> bool {
    w.chars()
        .all(|c| matches!(c, 'i' | 'v' | 'x' | 'l' | 'c' | 'I' | 'V' | 'X' | 'L' | 'C'))
}

fn sentence_end(text: &str) -> bool {
    text.trim_end().ends_with(['.', ':', ';', ',', '?', '!'])
}

/// Tags the lines of one page that is read for its structure.
pub(super) fn tag_page(
    lines: Vec<Line>,
    body: &Body,
    headings: bool,
    bold_headings: bool,
) -> Vec<Tagged> {
    let n = lines.len();
    let gap = |a: usize, b: usize| {
        lines[a].page != lines[b].page || (lines[b].y - lines[a].y).abs() > 1.15 * body.pitch
    };
    let gap_before = |i: usize| i == 0 || gap(i - 1, i);
    let gap_after = |i: usize| i + 1 >= n || gap(i, i + 1);
    let mut out = Vec::with_capacity(n);
    for (i, line) in lines.iter().enumerate() {
        let text = line.text();
        // A line of a table of contents is a line of its own.
        let toc = leader_dots(&text).is_some();
        let line = &if toc {
            Line {
                row: true,
                ..line.clone()
            }
        } else {
            line.clone()
        };
        let item = marker(&text, false);
        let big = line.size >= body.size * 1.12 && line.size - body.size >= 1.0;
        let kind = if headings
            && big
            && line.chars <= 120
            && !line.row
            && !(line.chars > 40 && sentence_end(&text))
        {
            Kind::Heading((line.size * 10.0).round() as i32)
        } else if bold_headings
            && line.bold_all
            && !big
            && line.size >= body.size * 0.95
            && line.chars <= 80
            && !line.row
            && !sentence_end(&text)
            && item.is_none()
            && (gap_before(i) || gap_after(i))
        {
            Kind::Heading(0)
        } else if let Some((ordered, _)) = item {
            Kind::Item {
                ordered,
                bullet: ordered.is_none().then(|| text.chars().next()).flatten(),
            }
        } else {
            Kind::Body
        };
        let runs = match (&kind, item) {
            (Kind::Item { .. }, Some((_, rest))) => {
                without_prefix(&line.runs, text.len() - rest.len())
            }
            _ => line.runs.clone(),
        };
        out.push(Tagged {
            line: line.clone(),
            kind,
            runs,
            solo: false,
        });
    }
    out
}

/// Whether a line is a rule made of characters, as a row of underscores
/// under a table's heads: a paragraph of its own, which the lines around it
/// do not run on to.
fn drawn_rule(text: &str) -> bool {
    let t = text.trim();
    let mut chars = t.chars();
    chars.next().is_some_and(|c| {
        matches!(c, '_' | '-' | '=' | '~' | '\u{2014}' | '\u{2500}')
            && t.chars().count() >= 8
            && chars.all(|d| d == c)
    })
}

/// Tags the lines of the plain text of a page that is not read by its layout:
/// each is a paragraph, and a line that starts with a bullet is a list item.
pub(super) fn tag_text(page: usize, text: &str) -> Vec<Tagged> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let fixed = real_bullets(raw.trim_end());
        let line = fixed.trim();
        if line.is_empty() {
            continue;
        }
        let (kind, shown) = match marker(line, true) {
            Some((ordered, rest)) => (
                Kind::Item {
                    ordered,
                    bullet: None,
                },
                rest.to_owned(),
            ),
            None => (Kind::Body, line.to_owned()),
        };
        out.push(Tagged {
            line: Line {
                page,
                x0: 0.0,
                x1: 0.0,
                y: 0.0,
                size: 0.0,
                second_x: 0.0,
                first_word: 0.0,
                runs: vec![(line.to_owned(), Look::default())],
                chars: line.chars().count(),
                bold_all: false,
                row: false,
                prose_row: false,
                pieces: Vec::new(),
                starts: Vec::new(),
                cells: Vec::new(),
                hidden: false,
                frame: None,
                col: 0,
                gap: 0.0,
            },
            kind,
            runs: vec![(shown, Look::default())],
            solo: true,
        });
    }
    out
}

/// The left and right of a page's text, and whether the right was measured
/// from the text rather than guessed.
#[derive(Clone, Copy, Debug)]
pub(super) struct Bounds {
    pub left: f32,
    pub right: f32,
    pub reliable: bool,
    /// Where the text's right edge is, for laying it out: at least as far
    /// as any line reaches.
    pub text_right: f32,
}

/// The left and right of the text of a page.
pub(super) fn margins(lines: &[Tagged], body: &Body, page_width: f32) -> Bounds {
    let mut lefts: HashMap<i32, usize> = HashMap::new();
    let mut rights: Vec<f32> = Vec::new();
    let mut furthest = f32::MIN;
    let mut framed: Option<(f32, f32)> = None;
    for t in lines {
        if let Some((l, r)) = t.line.frame {
            framed = Some(framed.map_or((l, r), |(a, b)| (a.min(l), b.max(r))));
            continue;
        }
        if !t.solo {
            furthest = furthest.max(t.line.x1);
        }
        if matches!(t.kind, Kind::Body) && (t.line.size - body.size).abs() < 0.6 && !t.line.row {
            if t.line.chars >= 20 {
                *lefts.entry((t.line.x0 / 2.0).round() as i32).or_default() += 1;
            }
            if t.line.chars >= 30 {
                rights.push(t.line.x1);
            }
        }
    }
    let no_lefts = lefts.is_empty();
    let left = lefts
        .into_iter()
        .max_by_key(|&(x, n)| (n, -x))
        .map(|(x, _)| x as f32 * 2.0)
        .or_else(|| lines.iter().map(|t| t.line.x0).min_by(f32::total_cmp))
        .unwrap_or(0.0);
    rights.sort_by(f32::total_cmp);
    // A page of columns: its text spans the columns.
    if let Some((l, r)) = framed {
        if no_lefts || rights.len() < 3 {
            return Bounds {
                left: l,
                right: r,
                reliable: true,
                text_right: r,
            };
        }
    }
    // With too few long lines to tell, the margins are taken to be equal.
    let reliable = rights.len() >= 8;
    let right = if rights.len() >= 3 {
        rights[(rights.len() * 9 / 10).min(rights.len() - 1)]
    } else {
        (page_width - left).max(left + 1.0)
    };
    // The text reaches at least as far as its furthest line; with margins as
    // wide on both sides close beyond that, it reaches to there.
    let mut text_right = right.max(furthest.min(page_width - 0.5 * left));
    let even = page_width - left;
    if even >= text_right && even - text_right <= 0.06 * page_width {
        text_right = even;
    }
    Bounds {
        left,
        right,
        reliable,
        text_right,
    }
}

/// Where a paragraph, heading or list item sits on its page.
#[derive(Debug, Clone)]
pub(super) struct Geo {
    pub page: usize,
    /// The first line's baseline and size.
    pub y: f32,
    pub size: f32,
    /// The page, baseline and size of the last line.
    pub last_page: usize,
    pub last_y: f32,
    pub last_size: f32,
    /// How many lines.
    pub lines: usize,
    /// The first line's left and right.
    pub x0: f32,
    pub x1: f32,
    /// The left of the lines after the first, the furthest left.
    pub rest_x0: Option<f32>,
    /// The right of the lines before the last: the least and the most.
    pub mid_x1: Option<(f32, f32)>,
    /// The last line's right.
    pub last_x1: f32,
    /// The usual distance from one baseline to the next.
    pub pitch: Option<f32>,
    /// The first line's pieces, for tab stops.
    pub pieces: Vec<(f32, f32, usize)>,
    /// Where the text of a list item starts, after its marker.
    pub text_x: f32,
    /// Lines whose centre is not that of the first line.
    pub off_centre: bool,
    /// Whether every line is drawn invisibly.
    pub hidden: bool,
    /// From a page that is read as plain text.
    pub solo: bool,
    /// A line drawn just below it: its middle, width and colour.
    pub rule_below: Option<(f32, f32, u32)>,
    /// A line drawn beside its last line, to its right: where it starts, if
    /// apart from the text, and where it ends.
    pub rule_beside: Option<(Option<f32>, f32)>,
    /// Its tab is drawn as dots, as a table of contents line's is.
    pub dots: bool,
    /// The column it is set in, and the gap, on a page of columns.
    pub frame: Option<(f32, f32)>,
    pub col: u8,
    pub gap: f32,
}

/// A paragraph, heading or list item being built.
struct Open {
    /// Where the marker or the first character starts.
    indent: f32,
    runs: Runs,
    lines: usize,
    /// Where the text of the lines that follow starts.
    x0: f32,
    last: Line,
    kind: Kind,
    solo: bool,
    geo: Geo,
    pitches: Vec<f32>,
}

fn append(runs: &mut Runs, more: &Runs) {
    // A word cut at the end of a line: a soft hyphen, or a hyphen after a
    // lowercase letter when the next line goes on in lowercase.
    let cut = {
        let last = runs.last().map_or("", |(t, _)| t.as_str());
        let first = more.first().map_or("", |(t, _)| t.as_str());
        let mut chars = last.chars().rev();
        match (chars.next(), chars.next()) {
            (Some('\u{ad}'), _) => true,
            (Some('-'), Some(before)) => {
                let word = last.rsplit(' ').next().unwrap_or("");
                before.is_lowercase()
                    && word.chars().count() >= 3
                    && first.chars().next().is_some_and(char::is_lowercase)
            }
            _ => false,
        }
    };
    if cut {
        if let Some((t, _)) = runs.last_mut() {
            t.pop();
        }
        if runs.last().is_some_and(|(t, _)| t.is_empty()) {
            runs.pop();
        }
    } else if !runs.is_empty() && !more.is_empty() && !ends_with_space(runs) {
        let before = runs.last().map(|(_, s)| *s).unwrap_or_default();
        let after = more.first().map(|(_, s)| *s).unwrap_or_default();
        if !more[0].0.starts_with(' ') {
            push_text(runs, " ", space_look(before, after));
        }
    }
    for (t, s) in more {
        push_text(runs, t, *s);
    }
}

/// One piece of the text, before the blocks are made.
pub(super) enum Elem {
    Heading(i32, Runs, Geo),
    Para(Runs, Geo),
    Item {
        ordered: Option<(u32, NumStyle)>,
        bullet: Option<char>,
        indent: f32,
        runs: Runs,
        geo: Geo,
    },
}

impl Elem {
    pub fn geo(&self) -> &Geo {
        match self {
            Elem::Heading(_, _, g) | Elem::Para(_, g) | Elem::Item { geo: g, .. } => g,
        }
    }
}

/// Whether the line `t` goes on the paragraph, heading or item `o`.
fn continues(o: &Open, t: &Tagged, body: &Body, bounds: Bounds) -> bool {
    let Bounds {
        left,
        right,
        reliable,
        ..
    } = bounds;
    let width = (right - left).max(1.0);
    let l = &t.line;
    if o.solo || t.solo {
        return false;
    }
    match (&o.kind, &t.kind) {
        (Kind::Heading(a), Kind::Heading(b)) => {
            // A heading that wraps: the same size, close below, and the last line full.
            return a == b
                && l.page == o.last.page
                && l.y > o.last.y
                && l.y - o.last.y <= 1.6 * l.size
                && o.lines < 3
                && o.last.x1 >= left + 0.6 * width;
        }
        (Kind::Heading(_), _) | (_, Kind::Heading(_)) | (_, Kind::Item { .. }) => return false,
        _ => {}
    }
    if o.last.row || l.row || (l.size - o.last.size).abs() > 0.5 {
        return false;
    }
    if drawn_rule(&o.last.text()) || drawn_rule(&l.text()) {
        return false;
    }
    if l.page == o.last.page && l.col == o.last.col {
        let dy = l.y - o.last.y;
        if dy <= 0.0 || dy > 1.35 * body.pitch.max(0.9 * l.size) {
            return false;
        }
        // Lines of one paragraph are evenly spaced.
        if !o.pitches.is_empty() {
            let p = o.pitches[o.pitches.len() / 2];
            if (dy - p).abs() > 0.25 * p.max(1.0) {
                return false;
            }
        }
    }
    let item = matches!(o.kind, Kind::Item { .. });
    // The line broke where the next word would still have fitted: a line
    // that ends there, not one that wrapped.
    let hyphen = o
        .runs
        .last()
        .is_some_and(|(t, _)| t.ends_with(['-', '\u{ad}']));
    if reliable && !hyphen && o.last.x1 + 0.28 * l.size + l.first_word <= right - 0.5 {
        return false;
    }
    // The last line stopped short.
    let short = if item { 0.6 } else { 0.75 };
    if o.last.x1 < left + short * width {
        return false;
    }
    let dx = l.x0 - o.x0;
    if dx >= 0.9 * body.size {
        return false;
    }
    if item {
        return l.x0 >= o.x0 - 0.5 * body.size;
    }
    // A line back at the margin after an indented first line goes on; after
    // the second line it starts something else.
    // Not back from a first-line indent: that is a line that was not at the margin.
    !((-dx >= 0.9 * body.size && o.lines > 1) || -dx > 4.0 * body.size)
}

fn geo_of(t: &Tagged) -> Geo {
    let l = &t.line;
    Geo {
        page: l.page,
        y: l.y,
        size: l.size,
        last_page: l.page,
        last_y: l.y,
        last_size: l.size,
        lines: 1,
        x0: l.x0,
        x1: l.x1,
        rest_x0: None,
        mid_x1: None,
        last_x1: l.x1,
        pitch: None,
        pieces: l.pieces.clone(),
        text_x: if matches!(t.kind, Kind::Item { .. }) {
            l.second_x
        } else {
            l.x0
        },
        off_centre: false,
        hidden: l.hidden,
        solo: t.solo,
        rule_below: None,
        rule_beside: None,
        dots: false,
        frame: l.frame,
        col: l.col,
        gap: l.gap,
    }
}

/// Reads the tagged lines into pieces, joining the lines of a paragraph.
pub(super) fn elems(
    tagged: Vec<Tagged>,
    body: &Body,
    bounds: &HashMap<usize, Bounds>,
) -> Vec<Elem> {
    let mut out: Vec<Elem> = Vec::new();
    let mut open: Option<Open> = None;
    fn close(open: &mut Option<Open>, out: &mut Vec<Elem>) {
        let Some(mut o) = open.take() else { return };
        o.pitches.sort_by(f32::total_cmp);
        o.geo.pitch = o.pitches.get(o.pitches.len() / 2).copied();
        out.push(match o.kind {
            Kind::Item { ordered, bullet } => Elem::Item {
                ordered,
                bullet,
                indent: o.indent,
                runs: o.runs,
                geo: o.geo,
            },
            Kind::Heading(size) => Elem::Heading(size, o.runs, o.geo),
            Kind::Body => Elem::Para(o.runs, o.geo),
        });
    }
    for t in tagged {
        let l = &t.line;
        let here = match l.frame {
            Some((left, right)) => Bounds {
                left,
                right,
                reliable: true,
                text_right: right,
            },
            None => bounds.get(&l.page).copied().unwrap_or(Bounds {
                left: l.x0,
                right: l.x1,
                reliable: false,
                text_right: l.x1,
            }),
        };
        if let Some(o) = open.as_mut() {
            if continues(o, &t, body, here) {
                append(&mut o.runs, &t.runs);
                let g = &mut o.geo;
                if l.page == o.last.page && o.pitches.len() < 64 {
                    o.pitches.push(l.y - o.last.y);
                }
                g.mid_x1 = Some(match g.mid_x1 {
                    Some((a, b)) => (a.min(g.last_x1), b.max(g.last_x1)),
                    None => (g.last_x1, g.last_x1),
                });
                g.rest_x0 = Some(g.rest_x0.map_or(l.x0, |x| x.min(l.x0)));
                g.lines += 1;
                g.last_page = l.page;
                g.last_y = l.y;
                g.last_size = l.size;
                g.last_x1 = l.x1;
                g.hidden &= l.hidden;
                let centre = (g.x0 + g.x1) / 2.0;
                if ((l.x0 + l.x1) / 2.0 - centre).abs() > 0.6 * l.size {
                    g.off_centre = true;
                }
                o.lines += 1;
                o.last = t.line;
                continue;
            }
        }
        close(&mut open, &mut out);
        let x0 = match t.kind {
            Kind::Item { .. } => l.second_x,
            _ => l.x0,
        };
        let geo = geo_of(&t);
        open = Some(Open {
            indent: l.x0,
            runs: t.runs,
            lines: 1,
            x0,
            last: t.line,
            kind: t.kind,
            solo: t.solo,
            geo,
            pitches: Vec::new(),
        });
    }
    close(&mut open, &mut out);
    out
}

/// The sizes of the headings of `elems`, biggest first, with sizes within half
/// a point counted as one.
pub(super) fn heading_sizes_of<'a>(elems: impl Iterator<Item = &'a Elem>) -> Vec<i32> {
    let mut sizes: Vec<i32> = elems
        .filter_map(|e| match e {
            Elem::Heading(s, _, _) if *s > 0 => Some(*s),
            _ => None,
        })
        .collect();
    sizes.sort_unstable_by(|a, b| b.cmp(a));
    sizes.dedup_by(|b, a| (*a - *b).abs() <= 5);
    sizes
}
