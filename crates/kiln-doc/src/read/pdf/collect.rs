//! The first stage: every character a PDF draws, with where, how big, in
//! which face and colour, in the order the file draws them; and the lines,
//! boxes and pictures drawn on each page.

use std::collections::HashMap;

use pdf_extract::{
    ColorSpace, FontFace, MediaBox, OutputDev, OutputError, Path, PathOp, Stream, Stripe, Transform,
};

use super::fonts;
use super::image::{self, Picture};
use crate::limits::{
    MAX_MEDIA_BYTES, MAX_PDF_READ_GLYPHS, MAX_PDF_READ_PAGES, MAX_PDF_READ_TEXT_BYTES,
};
use crate::model::{FontKind, Style};

/// Most lines and boxes kept from one page: a page past it is a drawing, and
/// the rest of its shapes are not looked at.
pub(super) const MAX_PAGE_SHAPES: usize = 20_000;
/// The most steps one path may have for its lines and boxes to be read.
const MAX_PATH_POINTS: usize = 4 * MAX_PAGE_SHAPES;
/// The most pictures a page may try to read, whether they can be read or not.
const MAX_PAGE_PICTURE_TRIES: usize = 2 * MAX_PAGE_PICTURES;
/// The widest or tallest page whose layout is read, in points: the largest
/// page a PDF can have.
const MAX_PAGE_SIZE: f64 = 14_400.0;
/// Most pictures kept from one page.
const MAX_PAGE_PICTURES: usize = 200;
/// Most fonts told apart in one document; past it, a font is the first one.
const MAX_FONTS: usize = 4_096;
/// A filled shape no thicker than this, in points, is a line.
const RULE_THICKNESS: f32 = 2.5;

/// One drawn character, or the few characters of a ligature.
#[derive(Debug, Clone, Copy)]
pub(super) struct Glyph {
    /// Where its text starts in [`Page::text`].
    pub start: u32,
    /// How many bytes of [`Page::text`] it takes.
    pub len: u8,
    /// Left edge, in points from the page's left.
    pub x: f32,
    /// Baseline, in points from the page's top.
    pub y: f32,
    /// How far the character advances, in points.
    pub advance: f32,
    /// The size it is drawn at, in points.
    pub size: f32,
    /// Bold, italic or both.
    pub style: Style,
    /// Whether the character starts a word the file draws: a gap before it
    /// may be a space.
    pub word_start: bool,
    /// Drawn invisibly: the text of a scanned page that was recognised.
    pub hidden: bool,
    /// The font, an index into [`Collector::fonts`].
    pub font: u16,
    /// The colour as 0xRRGGBB.
    pub color: u32,
    /// The link it is part of, plus one, or 0.
    pub link: u16,
    /// The colour of a small box drawn behind it, as 0xRRGGBB, with the box
    /// counted in the top byte.
    pub shade: Option<u32>,
    /// Drawn turned or mirrored.
    pub turned: bool,
    /// In a font the file says sets every character as wide.
    pub mono: bool,
}

/// A straight line drawn on a page, or a filled box thin enough to be one:
/// the rectangle it covers, top-down.
#[derive(Debug, Clone, Copy)]
pub(super) struct Rule {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub color: u32,
}

impl Rule {
    pub fn horizontal(&self) -> bool {
        self.x1 - self.x0 >= self.y1 - self.y0
    }

    /// How thick the line is.
    pub fn width(&self) -> f32 {
        (self.x1 - self.x0).min(self.y1 - self.y0)
    }
}

/// A filled area of a page: its bounds, top-down, and colour.
#[derive(Debug, Clone, Copy)]
pub(super) struct Fill {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub color: u32,
}

/// A picture drawn on a page: where, and which of [`Collector::pictures`].
#[derive(Debug, Clone, Copy)]
pub(super) struct Placed {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub picture: u32,
    /// How opaque it is drawn, from 0 to 1.
    pub alpha: f32,
}

/// One page's characters and shapes.
#[derive(Debug, Default)]
pub(super) struct Page {
    /// The page's width and height in points.
    pub width: f32,
    pub height: f32,
    /// The characters' text, back to back.
    pub text: String,
    pub glyphs: Vec<Glyph>,
    /// How many characters are drawn turned or mirrored, which a layout of
    /// lines cannot read.
    pub turned: usize,
    pub rules: Vec<Rule>,
    pub fills: Vec<Fill>,
    pub pictures: Vec<Placed>,
    /// Whether the page drew more shapes than are kept.
    pub busy: bool,
    /// How many pictures the page has drawn, read or not.
    pub picture_tries: usize,
    /// The left and top of the page's media box, in PDF units.
    pub llx: f32,
    pub ury: f32,
}

impl Page {
    pub fn text_of(&self, g: &Glyph) -> &str {
        &self.text[g.start as usize..g.start as usize + g.len as usize]
    }
}

/// A font as the document names it.
#[derive(Debug, Clone)]
pub(super) struct Font {
    pub family: Option<String>,
    pub kind: FontKind,
}

/// Why the collection stopped before its end.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Stop {
    Cancelled,
    TooBig,
}

pub(super) struct Collector<'a> {
    pub pages: Vec<Page>,
    pub stop: Option<Stop>,
    pub fonts: Vec<Font>,
    pub pictures: Vec<Picture>,
    doc: &'a lopdf::Document,
    cancel: &'a dyn Fn() -> bool,
    glyphs: usize,
    text_bytes: usize,
    picture_bytes: u64,
    flip: Transform,
    style: Style,
    font: u16,
    color: u32,
    hidden: bool,
    /// How opaque what is drawn next is filled, from 0 to 1.
    alpha: f32,
    word_start: bool,
    font_ids: HashMap<String, u16>,
    /// Pictures already decoded, by the address of their stream.
    picture_ids: HashMap<usize, Option<u32>>,
    /// The stripes of the pattern the next path is filled with.
    stripes: Vec<Stripe>,
}

impl<'a> Collector<'a> {
    pub fn new(doc: &'a lopdf::Document, cancel: &'a dyn Fn() -> bool) -> Self {
        Collector {
            pages: Vec::new(),
            stop: None,
            fonts: vec![Font {
                family: None,
                kind: FontKind::Unknown,
            }],
            pictures: Vec::new(),
            doc,
            cancel,
            glyphs: 0,
            text_bytes: 0,
            picture_bytes: 0,
            flip: Transform::identity(),
            style: Style::empty(),
            font: 0,
            color: 0,
            hidden: false,
            alpha: 1.0,
            word_start: true,
            font_ids: HashMap::new(),
            picture_ids: HashMap::new(),
            stripes: Vec::new(),
        }
    }

    fn halt(&mut self, why: Stop) -> OutputError {
        self.stop = Some(why);
        OutputError::FormatError(std::fmt::Error)
    }

    /// `ctm` then the flip to page coordinates, top-down.
    fn to_page(&self, ctm: &Transform) -> Transform {
        ctm.post_transform(&self.flip)
    }
}

/// The colour `c` (0xRRGGBB) drawn `alpha` opaque on white.
pub(super) fn fade_rgb(c: u32, alpha: f32) -> u32 {
    let a = alpha.clamp(0.0, 1.0);
    let ch = |shift: u32| {
        let v = ((c >> shift) & 0xff) as f32;
        ((255.0 - a * (255.0 - v)).round() as u32).min(255) << shift
    };
    ch(16) | ch(8) | ch(0)
}

fn apply(m: &Transform, x: f64, y: f64) -> (f32, f32) {
    (
        (x * m.m11 + y * m.m21 + m.m31) as f32,
        (x * m.m12 + y * m.m22 + m.m32) as f32,
    )
}

fn sane(v: f32) -> bool {
    v.is_finite() && v.abs() < 1e6
}

/// A colour as 0xRRGGBB, from a colour space and its components. No colour
/// at all is black, which is where a PDF's colour starts.
pub(super) fn rgb_of(space: &ColorSpace, c: &[f64]) -> Option<u32> {
    let unit = |v: f64| -> u32 {
        if v.is_finite() {
            (v.clamp(0.0, 1.0) * 255.0).round() as u32
        } else {
            0
        }
    };
    let rgb = |r: u32, g: u32, b: u32| (r << 16) | (g << 8) | b;
    let gray = |v: f64| rgb(unit(v), unit(v), unit(v));
    let cmyk = |c: &[f64]| {
        let k = 1.0 - c[3].clamp(0.0, 1.0);
        let f = |v: f64| unit((1.0 - v.clamp(0.0, 1.0)) * k);
        rgb(f(c[0]), f(c[1]), f(c[2]))
    };
    if c.is_empty() {
        return Some(0);
    }
    match space {
        ColorSpace::DeviceGray | ColorSpace::CalGray(_) => Some(gray(c[0])),
        ColorSpace::DeviceRGB | ColorSpace::CalRGB(_) if c.len() >= 3 => {
            Some(rgb(unit(c[0]), unit(c[1]), unit(c[2])))
        }
        ColorSpace::DeviceCMYK if c.len() >= 4 => Some(cmyk(c)),
        ColorSpace::ICCBased(_) | ColorSpace::DeviceN | ColorSpace::Pattern => match c.len() {
            1 => Some(gray(c[0])),
            3 => Some(rgb(unit(c[0]), unit(c[1]), unit(c[2]))),
            4 => Some(cmyk(c)),
            _ => None,
        },
        // A spot colour's tint, as the grey it prints in most often.
        ColorSpace::Separation(_) => Some(gray(1.0 - c[0])),
        _ => None,
    }
}

/// The style a font face stands for: the font's name first, since a
/// descriptor's flags are often missing or wrong, then its descriptor.
pub(super) fn style_of(face: &FontFace) -> Style {
    let name: String = face
        .base_font
        .rsplit('+')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut style = Style::empty();
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    // `Flags` bit 19 is ForceBold and bit 7 is Italic.
    if has(&[
        "bold",
        "black",
        "heavy",
        "semibold",
        "demibold",
        "extrabold",
    ]) || name.ends_with("-bd")
        || name.ends_with(",bd")
        || face.weight >= 600.0
        || face.flags & (1 << 18) != 0
    {
        style.insert(Style::BOLD);
    }
    if has(&["italic", "oblique"])
        || name.ends_with("-it")
        || name.ends_with(",it")
        || face.flags & (1 << 6) != 0
        || face.italic_angle != 0.0
    {
        style.insert(Style::ITALIC);
    }
    style
}

impl OutputDev for Collector<'_> {
    fn begin_page(
        &mut self,
        _page_num: u32,
        media_box: &MediaBox,
        _art_box: Option<(f64, f64, f64, f64)>,
    ) -> Result<(), OutputError> {
        if (self.cancel)() {
            return Err(self.halt(Stop::Cancelled));
        }
        if self.pages.len() >= MAX_PDF_READ_PAGES {
            return Err(self.halt(Stop::TooBig));
        }
        let width = (media_box.urx - media_box.llx).abs();
        let height = (media_box.ury - media_box.lly).abs();
        // A page whose size is nonsense has no layout to read.
        if !(width.is_finite() && height.is_finite())
            || !(1.0..=MAX_PAGE_SIZE).contains(&width)
            || !(1.0..=MAX_PAGE_SIZE).contains(&height)
        {
            return Err(self.halt(Stop::TooBig));
        }
        self.flip = Transform::row_major(1.0, 0.0, 0.0, -1.0, -media_box.llx, media_box.ury);
        self.pages.push(Page {
            width: width as f32,
            height: height as f32,
            llx: media_box.llx as f32,
            ury: media_box.ury as f32,
            ..Page::default()
        });
        self.style = Style::empty();
        self.font = 0;
        self.color = 0;
        self.hidden = false;
        Ok(())
    }

    fn end_page(&mut self) -> Result<(), OutputError> {
        Ok(())
    }

    fn font_changed(&mut self, face: &FontFace) -> Result<(), OutputError> {
        self.style = style_of(face);
        let family = fonts::family(face);
        let key = format!("{}\u{0}{}", family.as_deref().unwrap_or(""), face.flags);
        self.font = match self.font_ids.get(&key) {
            Some(&id) => id,
            None if self.fonts.len() < MAX_FONTS => {
                let id = self.fonts.len() as u16;
                let kind = fonts::kind(face, family.as_deref());
                self.fonts.push(Font { family, kind });
                self.font_ids.insert(key, id);
                id
            }
            None => 0,
        };
        Ok(())
    }

    fn text_paint(
        &mut self,
        space: &ColorSpace,
        color: &[f64],
        render_mode: i64,
    ) -> Result<(), OutputError> {
        self.color = rgb_of(space, color).unwrap_or(0);
        self.hidden = render_mode == 3 || render_mode == 7;
        Ok(())
    }

    fn output_character(
        &mut self,
        trm: &Transform,
        width: f64,
        _spacing: f64,
        font_size: f64,
        text: &str,
    ) -> Result<(), OutputError> {
        if self.glyphs >= MAX_PDF_READ_GLYPHS || self.text_bytes >= MAX_PDF_READ_TEXT_BYTES {
            return Err(self.halt(Stop::TooBig));
        }
        if self.glyphs % 4096 == 0 && (self.cancel)() {
            return Err(self.halt(Stop::Cancelled));
        }
        let word_start = std::mem::replace(&mut self.word_start, false);
        let (style, font, hidden) = (self.style, self.font, self.hidden);
        let mono = self
            .fonts
            .get(usize::from(font))
            .is_some_and(|f| f.kind == FontKind::Mono);
        // Characters filled see-through are drawn on the page as their colour
        // faded into white.
        let color = if self.alpha < 0.98 {
            fade_rgb(self.color, self.alpha)
        } else {
            self.color
        };
        let flip = self.flip;
        let Some(page) = self.pages.last_mut() else {
            return Ok(());
        };
        let pos = trm.post_transform(&flip);
        // The size on the page: the font size scaled the way pdf-extract
        // scales it, and the width of the character in the same scale.
        let scaled_x = font_size * (trm.m11 + trm.m21);
        let scaled_y = font_size * (trm.m12 + trm.m22);
        let size = (scaled_x * scaled_y).abs().sqrt();
        let (x, y) = (pos.m31, pos.m32);
        // A place or size far off the page is nonsense; one this big would also
        // overflow what the layout does with it.
        let sane = |v: f64| v.is_finite() && v.abs() < 1e7;
        if !(sane(x) && sane(y) && sane(size)) || text.len() > u8::MAX as usize {
            return Ok(());
        }
        let turned = trm.m12.abs() > 0.05 * trm.m11.abs() || trm.m11 < 0.0 || trm.m22 < 0.0;
        if turned {
            page.turned += 1;
        }
        self.glyphs += 1;
        self.text_bytes += text.len();
        let start = page.text.len() as u32;
        page.text.push_str(text);
        page.glyphs.push(Glyph {
            start,
            len: text.len() as u8,
            x: x as f32,
            y: y as f32,
            advance: (width * size) as f32,
            size: size as f32,
            style,
            word_start,
            hidden,
            font,
            color,
            link: 0,
            shade: None,
            turned,
            mono,
        });
        Ok(())
    }

    fn begin_word(&mut self) -> Result<(), OutputError> {
        self.word_start = true;
        Ok(())
    }

    fn end_word(&mut self) -> Result<(), OutputError> {
        Ok(())
    }

    fn end_line(&mut self) -> Result<(), OutputError> {
        Ok(())
    }

    fn paint_path(
        &mut self,
        ctm: &Transform,
        fill: Option<(&ColorSpace, &[f64])>,
        stroke: Option<(&ColorSpace, &[f64], f64)>,
        path: &Path,
    ) -> Result<(), OutputError> {
        let m = self.to_page(ctm);
        let stripes = std::mem::take(&mut self.stripes);
        let Some(page) = self.pages.last_mut() else {
            return Ok(());
        };
        if page.rules.len() + page.fills.len() >= MAX_PAGE_SHAPES {
            page.busy = true;
            return Ok(());
        }
        // The subpaths, as points on the page, and whether each has curves.
        let mut subpaths: Vec<(Vec<(f32, f32)>, bool)> = Vec::new();
        if path.ops.len() > MAX_PATH_POINTS {
            page.busy = true;
            return Ok(());
        }
        for op in &path.ops {
            match *op {
                PathOp::MoveTo(x, y) => subpaths.push((vec![apply(&m, x, y)], false)),
                PathOp::LineTo(x, y) => match subpaths.last_mut() {
                    Some((pts, _)) => pts.push(apply(&m, x, y)),
                    None => subpaths.push((vec![apply(&m, x, y)], false)),
                },
                PathOp::CurveTo(_, _, _, _, x, y) => match subpaths.last_mut() {
                    Some((pts, curved)) => {
                        pts.push(apply(&m, x, y));
                        *curved = true;
                    }
                    None => subpaths.push((vec![apply(&m, x, y)], true)),
                },
                PathOp::Rect(x, y, w, h) => {
                    let pts = vec![
                        apply(&m, x, y),
                        apply(&m, x + w, y),
                        apply(&m, x + w, y + h),
                        apply(&m, x, y + h),
                        apply(&m, x, y),
                    ];
                    subpaths.push((pts, false));
                }
                PathOp::Close => {
                    if let Some((pts, _)) = subpaths.last_mut() {
                        if let Some(&first) = pts.first() {
                            pts.push(first);
                        }
                    }
                }
            }
            if subpaths.len() > MAX_PAGE_SHAPES {
                page.busy = true;
                return Ok(());
            }
        }
        let scale = ((ctm.m11 * ctm.m22 - ctm.m12 * ctm.m21).abs().sqrt()) as f32;
        if let Some((space, color, line_width)) = stroke {
            let color = rgb_of(space, color).unwrap_or(0);
            // A line of width 0 is the thinnest the device draws.
            let w = ((line_width as f32) * scale).max(0.25);
            for (pts, curved) in &subpaths {
                if *curved {
                    continue;
                }
                for seg in pts.windows(2) {
                    let ((ax, ay), (bx, by)) = (seg[0], seg[1]);
                    if !(sane(ax) && sane(ay) && sane(bx) && sane(by)) || w > 20.0 {
                        continue;
                    }
                    let (x0, x1) = (ax.min(bx), ax.max(bx));
                    let (y0, y1) = (ay.min(by), ay.max(by));
                    let rule = if y1 - y0 < 0.5 && x1 - x0 > 0.5 {
                        Rule {
                            x0,
                            x1,
                            y0: y0 - w / 2.0,
                            y1: y0 + w / 2.0,
                            color,
                        }
                    } else if x1 - x0 < 0.5 && y1 - y0 > 0.5 {
                        Rule {
                            x0: x0 - w / 2.0,
                            x1: x0 + w / 2.0,
                            y0,
                            y1,
                            color,
                        }
                    } else {
                        continue;
                    };
                    if page.rules.len() + page.fills.len() >= MAX_PAGE_SHAPES {
                        page.busy = true;
                        return Ok(());
                    }
                    page.rules.push(rule);
                }
            }
        }
        if let Some((space, color)) = fill {
            let Some(color) = rgb_of(space, color) else {
                return Ok(());
            };
            for (pts, _) in &subpaths {
                if pts.len() < 3 {
                    continue;
                }
                let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for &(x, y) in pts {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
                if !(sane(x0) && sane(y0) && sane(x1) && sane(y1)) {
                    continue;
                }
                let (w, h) = (x1 - x0, y1 - y0);
                if page.rules.len() + page.fills.len() >= MAX_PAGE_SHAPES {
                    page.busy = true;
                    return Ok(());
                }
                if w.min(h) <= RULE_THICKNESS && w.max(h) >= 2.0 * w.min(h) && w.max(h) > 3.0 {
                    // A line filled with a striped pattern is a line of each
                    // stripe, side by side.
                    if w > h && !stripes.is_empty() {
                        for s in &stripes {
                            let (a, b) = (x0 + s.from as f32 * w, x0 + s.to as f32 * w);
                            if page.rules.len() + page.fills.len() >= MAX_PAGE_SHAPES {
                                page.busy = true;
                                return Ok(());
                            }
                            if b - a > 0.5 {
                                page.rules.push(Rule {
                                    x0: a,
                                    y0,
                                    x1: b,
                                    y1,
                                    color: rgb_of(&ColorSpace::DeviceRGB, &s.rgb).unwrap_or(color),
                                });
                            }
                        }
                        continue;
                    }
                    page.rules.push(Rule {
                        x0,
                        y0,
                        x1,
                        y1,
                        color,
                    });
                } else if w > 1.0 && h > 1.0 {
                    page.fills.push(Fill {
                        x0,
                        y0,
                        x1,
                        y1,
                        color,
                    });
                }
            }
        }
        Ok(())
    }

    fn fill_stripes(&mut self, stripes: &[Stripe]) -> Result<(), OutputError> {
        self.stripes = stripes.to_vec();
        Ok(())
    }

    fn fill_alpha(&mut self, alpha: f64) -> Result<(), OutputError> {
        self.alpha = if alpha.is_finite() {
            alpha.clamp(0.0, 1.0) as f32
        } else {
            1.0
        };
        Ok(())
    }

    fn image(&mut self, ctm: &Transform, stream: &Stream) -> Result<(), OutputError> {
        let m = self.to_page(ctm);
        let corners = [
            apply(&m, 0.0, 0.0),
            apply(&m, 1.0, 0.0),
            apply(&m, 0.0, 1.0),
            apply(&m, 1.0, 1.0),
        ];
        let x0 = corners.iter().map(|c| c.0).fold(f32::MAX, f32::min);
        let x1 = corners.iter().map(|c| c.0).fold(f32::MIN, f32::max);
        let y0 = corners.iter().map(|c| c.1).fold(f32::MAX, f32::min);
        let y1 = corners.iter().map(|c| c.1).fold(f32::MIN, f32::max);
        if !(sane(x0) && sane(x1) && sane(y0) && sane(y1)) || x1 - x0 < 2.0 || y1 - y0 < 2.0 {
            return Ok(());
        }
        if (self.cancel)() {
            return Err(self.halt(Stop::Cancelled));
        }
        let Some(page) = self.pages.last_mut() else {
            return Ok(());
        };
        page.picture_tries += 1;
        if page.pictures.len() >= MAX_PAGE_PICTURES || page.picture_tries > MAX_PAGE_PICTURE_TRIES {
            return Ok(());
        }
        let key = stream as *const Stream as usize;
        let id = match self.picture_ids.get(&key) {
            Some(id) => *id,
            None => {
                let decoded = if self.picture_bytes < MAX_MEDIA_BYTES / 2 {
                    image::decode(self.doc, stream)
                } else {
                    None
                };
                let id = decoded.map(|p| {
                    self.picture_bytes += p.bytes.len() as u64;
                    self.pictures.push(p);
                    (self.pictures.len() - 1) as u32
                });
                self.picture_ids.insert(key, id);
                id
            }
        };
        if let (Some(picture), Some(page)) = (id, self.pages.last_mut()) {
            page.pictures.push(Placed {
                x0,
                y0,
                x1,
                y1,
                picture,
                alpha: self.alpha,
            });
        }
        Ok(())
    }
}
