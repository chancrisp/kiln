//! Which pictures may enter a document, and where a reader may fetch them from.
//!
//! A picture is admitted only as PNG, JPEG, GIF or WebP, or as SVG text that
//! has a plain `<svg` root. Other raster formats are decoded and kept as PNG.
//! Anything over 50 megapixels, or anything that does not decode, is dropped
//! and its alternative text stays. The SVG check here is a sniff only:
//! kiln-core runs its `svg_guard` on an SVG before it is drawn.

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::{Component, Path};

use image::{ImageFormat, ImageReader, Limits};

use crate::limits::MAX_MEDIA_BYTES;
use crate::model::{Block, Document, FloatContent, Inline, Media, MediaId, Style};

/// Most pixels a picture may hold.
pub const MAX_PIXELS: u64 = 50_000_000;

/// Admits a picture. Returns the MIME type and the bytes to store, or `None`
/// when the picture is not admitted.
pub fn admit(bytes: Vec<u8>) -> Option<(String, Vec<u8>)> {
    if bytes.is_empty() {
        return None;
    }
    if looks_like_svg(&bytes) {
        return Some(("image/svg+xml".to_string(), bytes));
    }
    let format = image::guess_format(&bytes).ok()?;
    let (w, h) = ImageReader::with_format(Cursor::new(&bytes), format)
        .into_dimensions()
        .ok()?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return None;
    }
    let mime = match format {
        ImageFormat::Png => "image/png",
        ImageFormat::Jpeg => "image/jpeg",
        ImageFormat::Gif => "image/gif",
        ImageFormat::WebP => "image/webp",
        _ => return reencode_png(&bytes, format),
    };
    Some((mime.to_string(), bytes))
}

/// Decodes a raster picture of another format and writes it as PNG.
fn reencode_png(bytes: &[u8], format: ImageFormat) -> Option<(String, Vec<u8>)> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_alloc = Some(1024 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let mut out = Cursor::new(Vec::new());
    if img.write_to(&mut out, ImageFormat::Png).is_err() {
        out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img.to_rgba8())
            .write_to(&mut out, ImageFormat::Png)
            .ok()?;
    }
    Some(("image/png".to_string(), out.into_inner()))
}

/// Whether `bytes` are UTF-8 text with an `<svg` root element and no
/// internal DTD subset.
pub fn looks_like_svg(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let mut rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    loop {
        rest = rest.trim_start();
        if let Some(r) = rest.strip_prefix("<?") {
            match r.find("?>") {
                Some(i) => rest = &r[i + 2..],
                None => return false,
            }
        } else if let Some(r) = rest.strip_prefix("<!--") {
            match r.find("-->") {
                Some(i) => rest = &r[i + 3..],
                None => return false,
            }
        } else if rest
            .get(..9)
            .is_some_and(|h| h.eq_ignore_ascii_case("<!doctype"))
        {
            let Some(end) = rest.find('>') else {
                return false;
            };
            if rest[..end].contains('[') {
                return false;
            }
            rest = &rest[end + 1..];
        } else {
            break;
        }
    }
    match rest.strip_prefix("<svg") {
        Some(r) => r
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_whitespace() || c == '>' || c == '/'),
        None => false,
    }
}

/// Reads a picture that an HTML or Markdown file refers to by a relative
/// path. The path must stay inside `base_dir` once both are canonical: a
/// URL scheme, a drive letter, a UNC or device path, an absolute path, a
/// `..` that leaves the folder and a link out of the folder are all refused.
/// The bytes are returned as read; [`admit`] decides whether they enter the
/// document.
pub fn local_picture(base_dir: &Path, src: &str) -> Option<(String, Vec<u8>)> {
    let src = src.trim();
    let src = src.split(['#', '?']).next().unwrap_or("");
    let decoded = String::from_utf8(percent_decode(src.as_bytes())).ok()?;
    if decoded.is_empty()
        || decoded.starts_with(['/', '\\'])
        || decoded.contains(|c: char| c == ':' || c.is_control() || "*?\"<>|".contains(c))
    {
        return None;
    }
    let relative = Path::new(&decoded);
    for part in relative.components() {
        match part {
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                let stem = name.split('.').next().unwrap_or("").trim_end();
                if is_device_name(stem) {
                    return None;
                }
            }
            Component::ParentDir | Component::CurDir => {}
            _ => return None,
        }
    }
    let base = base_dir.canonicalize().ok()?;
    let path = base_dir.join(relative).canonicalize().ok()?;
    if !path.starts_with(&base) {
        return None;
    }
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_MEDIA_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    std::fs::File::open(&path)
        .ok()?
        .take(MAX_MEDIA_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    Some((mime_for_extension(&ext).to_string(), bytes))
}

fn is_device_name(stem: &str) -> bool {
    let s = stem.to_ascii_uppercase();
    matches!(
        s.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ((s.starts_with("COM") || s.starts_with("LPT"))
        && s.len() == 4
        && s.as_bytes()[3].is_ascii_digit())
}

fn mime_for_extension(ext: &str) -> &'static str {
    match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        _ => "application/octet-stream",
    }
}

/// The file extension for an admitted picture's MIME type.
pub fn extension_for_mime(mime: &str) -> &'static str {
    match mime {
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        _ => "png",
    }
}

fn is_data_uri(src: &str) -> bool {
    src.trim()
        .get(..5)
        .is_some_and(|h| h.eq_ignore_ascii_case("data:"))
}

/// Decodes a `data:` URI into its MIME type and bytes.
pub fn data_uri(src: &str) -> Option<(String, Vec<u8>)> {
    if !is_data_uri(src) {
        return None;
    }
    let src = src.trim();
    let (meta, data) = src[5..].split_once(',')?;
    let mut parts = meta.split(';');
    let mime = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let base64 = parts.any(|p| p.trim().eq_ignore_ascii_case("base64"));
    let bytes = if base64 {
        base64_decode(data)?
    } else {
        percent_decode(data.as_bytes())
    };
    Some((mime, bytes))
}

/// Writes `bytes` as a `data:` URI.
pub fn to_data_uri(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", base64_encode(bytes))
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Standard base64; white space and missing padding are accepted.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            c if c.is_ascii_whitespace() => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Decodes `%XX` escapes; a `%` that does not start one is kept.
pub fn percent_decode(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

/// What a reader calls to fetch a picture it does not hold itself: it maps a
/// picture source to its MIME type and bytes.
pub type Resolve<'a> = &'a dyn Fn(&str) -> Option<(String, Vec<u8>)>;

/// A reader's way of turning a picture source into stored media.
pub(crate) struct Pictures<'a> {
    resolve: Resolve<'a>,
    cache: HashMap<String, Option<MediaId>>,
}

impl<'a> Pictures<'a> {
    pub(crate) fn new(resolve: Resolve<'a>) -> Self {
        Pictures {
            resolve,
            cache: HashMap::new(),
        }
    }

    /// Stores the picture that `src` names and returns its id. A `data:` URI
    /// is decoded here; any other source goes to the resolver. `None` means
    /// the picture is dropped.
    pub(crate) fn get(&mut self, media: &mut Media, src: &str) -> Option<MediaId> {
        let key = (src.len() <= 4096).then(|| src.to_string());
        if let Some(hit) = key.as_ref().and_then(|k| self.cache.get(k)) {
            return *hit;
        }
        let found = if media.total_bytes() > MAX_MEDIA_BYTES {
            None
        } else {
            let raw = if is_data_uri(src) {
                data_uri(src)
            } else {
                (self.resolve)(src)
            };
            raw.and_then(|(_, bytes)| admit(bytes))
                .map(|(mime, bytes)| {
                    let name = format!(
                        "image{}.{}",
                        media.items().len() + 1,
                        extension_for_mime(&mime)
                    );
                    media.add(&mime, bytes, &name)
                })
        };
        if let Some(k) = key {
            self.cache.insert(k, found);
        }
        found
    }
}

/// The natural size of an SVG picture in points, from its `width` and
/// `height`, or from its `viewBox` when those are missing or relative.
pub(crate) fn svg_size_pt(bytes: &[u8]) -> Option<(f32, f32)> {
    let text = std::str::from_utf8(bytes).ok()?;
    let xml = crate::xml::parse(text).ok()?;
    let root = xml.root_element();
    let length = |name: &str| -> Option<f32> {
        let v = root.attribute(name)?.trim();
        let end = v
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')))
            .unwrap_or(v.len());
        let n: f32 = v[..end].parse().ok()?;
        let per = match v[end..].trim() {
            "" | "px" => 0.75,
            "pt" => 1.0,
            "pc" => 12.0,
            "in" => 72.0,
            "cm" => 72.0 / 2.54,
            "mm" => 72.0 / 25.4,
            _ => return None,
        };
        Some(n * per).filter(|v| v.is_finite() && *v > 0.0)
    };
    let view_box = || -> Option<(f32, f32)> {
        let nums: Vec<f32> = root
            .attribute("viewBox")?
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|p| !p.is_empty())
            .map(|p| p.parse().ok())
            .collect::<Option<_>>()?;
        match nums[..] {
            [_, _, w, h] if w > 0.0 && h > 0.0 => Some((w * 0.75, h * 0.75)),
            _ => None,
        }
    };
    match (length("width"), length("height")) {
        (Some(w), Some(h)) => Some((w, h)),
        (Some(w), None) => view_box().map(|(vw, vh)| (w, w * vh / vw)),
        (None, Some(h)) => view_box().map(|(vw, vh)| (h * vw / vh, h)),
        (None, None) => view_box(),
    }
}

fn is_svg_mime(mime: &str) -> bool {
    mime.starts_with("image/svg")
}

/// What a caller gives [`replace_svgs`] to rasterise an SVG: it maps the SVG's
/// bytes to a MIME type and bytes, or to nothing.
pub type Render<'a> = &'a dyn Fn(&[u8]) -> Option<(String, Vec<u8>)>;

/// Swaps every SVG picture of `doc` for what `render` makes of its bytes: a
/// MIME type and the picture's bytes, which go through [`admit`]. Where
/// `render` gives nothing, or gives something that is not admitted or is
/// still an SVG, the picture is dropped and its alternative text stays.
///
/// Rasterising is left to the caller, which owns the SVG safety checks. The
/// pictures that result are held to [`MAX_MEDIA_BYTES`] together with the
/// ones that were already there: past it, a picture is dropped.
pub fn replace_svgs(doc: &mut Document, render: Render<'_>) {
    replace_svgs_capped(doc, render, MAX_MEDIA_BYTES);
}

fn replace_svgs_capped(doc: &mut Document, render: Render<'_>, max_bytes: u64) {
    if !doc.media.items().iter().any(|i| is_svg_mime(&i.mime)) {
        return;
    }
    let mut media = Media::default();
    let mut map: Vec<Option<MediaId>> = Vec::with_capacity(doc.media.items().len());
    // The pictures that are not SVGs stay, so they are counted first.
    let mut total: u64 = doc
        .media
        .items()
        .iter()
        .filter(|i| !is_svg_mime(&i.mime))
        .map(|i| i.bytes.len() as u64)
        .sum();
    for item in doc.media.items() {
        let found = if is_svg_mime(&item.mime) {
            render(&item.bytes)
                .and_then(|(_, bytes)| admit(bytes))
                .filter(|(mime, _)| !is_svg_mime(mime))
                .filter(|(_, bytes)| {
                    total += bytes.len() as u64;
                    total <= max_bytes
                })
                .map(|(mime, bytes)| {
                    let name = format!(
                        "image{}.{}",
                        media.items().len() + 1,
                        extension_for_mime(&mime)
                    );
                    media.add(&mime, bytes, &name)
                })
        } else {
            Some(media.add(&item.mime, item.bytes.clone(), &item.name))
        };
        map.push(found);
    }
    doc.media = media;
    fix_blocks(&mut doc.blocks, &map);
}

fn fix_blocks(blocks: &mut [Block], map: &[Option<MediaId>]) {
    for block in blocks {
        match block {
            Block::Heading { content, .. } | Block::Paragraph { content, .. } => {
                fix_inlines(content, map);
            }
            Block::List { items, .. } => items.iter_mut().for_each(|i| fix_blocks(i, map)),
            Block::Quote(inner) => fix_blocks(inner, map),
            Block::Styled { block, .. } => fix_blocks(std::slice::from_mut(&mut **block), map),
            Block::Table(t) => {
                fix_inlines(&mut t.caption, map);
                for cell in t.rows.iter_mut().flatten() {
                    fix_blocks(&mut cell.blocks, map);
                }
            }
            Block::Code { .. } | Block::Rule | Block::PageBreak => {}
        }
    }
}

fn fix_inlines(inlines: &mut Vec<Inline>, map: &[Option<MediaId>]) {
    let old = std::mem::take(inlines);
    for mut inline in old {
        match &mut inline {
            Inline::Image { media, alt, .. } => {
                match map.get(media.0 as usize).copied().flatten() {
                    Some(new) => *media = new,
                    None => {
                        if alt.is_empty() {
                            continue;
                        }
                        inline = Inline::Text {
                            text: std::mem::take(alt),
                            style: Style::empty(),
                        };
                    }
                }
            }
            Inline::Link { content, .. } | Inline::Span { content, .. } => {
                fix_inlines(content, map)
            }
            Inline::Note(blocks) => fix_blocks(blocks, map),
            Inline::Float(f) => match &mut f.content {
                FloatContent::Picture { media, .. } => {
                    match map.get(media.0 as usize).copied().flatten() {
                        Some(new) => *media = new,
                        None => continue,
                    }
                }
                FloatContent::Text(blocks) => fix_blocks(blocks, map),
                FloatContent::Line { .. } => {}
            },
            _ => {}
        }
        inlines.push(inline);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(shade: u8) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([shade, 0, 0, 255]));
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn rasterised_svgs_stay_within_the_picture_cap() {
        let mut doc = Document::default();
        let one = doc
            .media
            .add("image/svg+xml", b"<svg a/>".to_vec(), "a.svg");
        let two = doc
            .media
            .add("image/svg+xml", b"<svg b/>".to_vec(), "b.svg");
        let image = |media| Inline::Image {
            media,
            alt: "alt".into(),
            width_pt: None,
            height_pt: None,
        };
        doc.blocks = vec![Block::Paragraph {
            content: vec![image(one), image(two)],
            align: crate::model::Align::Left,
        }];
        // Each drawing is its own picture of a different size.
        let render = |svg: &[u8]| -> Option<(String, Vec<u8>)> {
            let shade = if svg.ends_with(b"a/>") { 1 } else { 2 };
            Some(("image/png".into(), png(shade)))
        };
        let one_picture = png(1).len() as u64;
        replace_svgs_capped(&mut doc, &render, one_picture + one_picture / 2);
        // The first fits; the second would take the pictures past the cap,
        // so it is dropped and its alt text stays.
        assert_eq!(doc.media.items().len(), 1);
        let Block::Paragraph { content, .. } = &doc.blocks[0] else {
            panic!()
        };
        assert!(matches!(&content[0], Inline::Image { .. }));
        assert!(matches!(&content[1], Inline::Text { text, .. } if text == "alt"));
    }
}
