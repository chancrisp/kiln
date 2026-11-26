//! The pictures a PDF draws, as files a word processor shows: a JPEG as it
//! is, and samples in grey, RGB, CMYK or a palette as a PNG. Anything else
//! (JPEG 2000, fax and JBIG2 compression, masks) is left out.

use std::io::{Cursor, Read};

use lopdf::{Dictionary, Document, Object, Stream};

/// Most pixels one picture may have.
const MAX_PIXELS: u64 = 40_000_000;
/// Most bytes of samples one picture's stream may unpack to.
const MAX_SAMPLE_BYTES: u64 = 4 * MAX_PIXELS + 1024;
/// The most pixels a picture drawn see-through is faded at.
const MAX_FADED_PIXELS: u64 = 8_000_000;

/// A decoded picture: its MIME type, its file's bytes, and its size in pixels.
pub(super) struct Picture {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

fn deref<'a>(doc: &'a Document, o: &'a Object) -> &'a Object {
    match o {
        Object::Reference(id) => doc.get_object(*id).unwrap_or(o),
        _ => o,
    }
}

fn get<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    dict.get(key).ok().map(|o| deref(doc, o))
}

fn int(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<i64> {
    match get(doc, dict, key)? {
        Object::Integer(i) => Some(*i),
        Object::Real(r) => Some(*r as i64),
        _ => None,
    }
}

fn filters(doc: &Document, dict: &Dictionary) -> Vec<Vec<u8>> {
    match get(doc, dict, b"Filter") {
        Some(Object::Name(n)) => vec![n.clone()],
        Some(Object::Array(a)) => a
            .iter()
            .filter_map(|o| match deref(doc, o) {
                Object::Name(n) => Some(n.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// How a picture's samples map to colour.
enum Space {
    Gray,
    Rgb,
    Cmyk,
    /// A palette of base-space colours, as RGB.
    Indexed(Vec<[u8; 3]>),
}

impl Space {
    fn components(&self) -> usize {
        match self {
            Space::Gray | Space::Indexed(_) => 1,
            Space::Rgb => 3,
            Space::Cmyk => 4,
        }
    }
}

fn base_space(doc: &Document, o: &Object) -> Option<Space> {
    match deref(doc, o) {
        Object::Name(n) => match n.as_slice() {
            b"DeviceGray" | b"CalGray" | b"G" => Some(Space::Gray),
            b"DeviceRGB" | b"CalRGB" | b"RGB" => Some(Space::Rgb),
            b"DeviceCMYK" | b"CMYK" => Some(Space::Cmyk),
            _ => None,
        },
        Object::Array(a) => {
            let name = match a.first().map(|o| deref(doc, o)) {
                Some(Object::Name(n)) => n.as_slice(),
                _ => return None,
            };
            match name {
                b"ICCBased" => {
                    let n = match a.get(1).map(|o| deref(doc, o)) {
                        Some(Object::Stream(s)) => int(doc, &s.dict, b"N").unwrap_or(3),
                        _ => 3,
                    };
                    match n {
                        1 => Some(Space::Gray),
                        3 => Some(Space::Rgb),
                        4 => Some(Space::Cmyk),
                        _ => None,
                    }
                }
                b"CalGray" => Some(Space::Gray),
                b"CalRGB" => Some(Space::Rgb),
                b"Indexed" | b"I" => {
                    let base = base_space(doc, a.get(1)?)?;
                    if matches!(base, Space::Indexed(_)) {
                        return None;
                    }
                    let hival = match a.get(2).map(|o| deref(doc, o)) {
                        Some(Object::Integer(i)) => (*i).clamp(0, 255) as usize,
                        _ => return None,
                    };
                    let table: Vec<u8> = match a.get(3).map(|o| deref(doc, o)) {
                        Some(Object::String(s, _)) => s.clone(),
                        Some(Object::Stream(s)) => s.decompressed_content().ok()?,
                        _ => return None,
                    };
                    let n = base.components();
                    let palette = (0..=hival)
                        .map(|i| {
                            let c = table.get(i * n..i * n + n).unwrap_or(&[0, 0, 0, 0][..n]);
                            to_rgb(&base, c)
                        })
                        .collect();
                    Some(Space::Indexed(palette))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn to_rgb(space: &Space, c: &[u8]) -> [u8; 3] {
    match space {
        Space::Gray => [c[0], c[0], c[0]],
        Space::Rgb => [c[0], c[1], c[2]],
        Space::Cmyk => {
            let k = 255 - u32::from(c[3]);
            let f = |v: u8| ((255 - u32::from(v)) * k / 255) as u8;
            [f(c[0]), f(c[1]), f(c[2])]
        }
        Space::Indexed(p) => p.get(usize::from(c[0])).copied().unwrap_or([0, 0, 0]),
    }
}

/// Inflates `data` to at most `limit` bytes.
fn inflate(data: &[u8], limit: u64) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let reader = flate2::read::ZlibDecoder::new(data);
    // A stream cut short still gives the samples it has.
    let _ = reader.take(limit + 1).read_to_end(&mut out);
    if out.is_empty() || out.len() as u64 > limit {
        return None;
    }
    Some(out)
}

/// Undoes the PNG predictors of rows `row_bytes` long, `bpp` bytes a pixel.
fn unpredict(data: &[u8], row_bytes: usize, bpp: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len());
    let mut prev = vec![0u8; row_bytes];
    for chunk in data.chunks(row_bytes + 1) {
        if chunk.len() < row_bytes + 1 {
            break;
        }
        let kind = chunk[0];
        let mut row = chunk[1..].to_vec();
        for i in 0..row_bytes {
            let a = if i >= bpp { row[i - bpp] } else { 0 };
            let b = prev[i];
            let c = if i >= bpp { prev[i - bpp] } else { 0 };
            let add = match kind {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                4 => {
                    let p = i16::from(a) + i16::from(b) - i16::from(c);
                    let (pa, pb, pc) = (
                        (p - i16::from(a)).abs(),
                        (p - i16::from(b)).abs(),
                        (p - i16::from(c)).abs(),
                    );
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
                _ => return None,
            };
            row[i] = row[i].wrapping_add(add);
        }
        out.extend_from_slice(&row);
        prev = row;
    }
    Some(out)
}

/// The samples of a stream that is compressed with Flate (or not at all),
/// as 8 bits a component, `comps` components a pixel.
fn samples(
    doc: &Document,
    s: &Stream,
    w: usize,
    h: usize,
    comps: usize,
    bpc: usize,
) -> Option<Vec<u8>> {
    let fs = filters(doc, &s.dict);
    let row_bits = w.checked_mul(comps)?.checked_mul(bpc)?;
    let row_bytes = row_bits.div_ceil(8);
    let need = row_bytes.checked_mul(h)?;
    if need as u64 > MAX_SAMPLE_BYTES {
        return None;
    }
    let raw = match fs.as_slice() {
        [] => s.content.clone(),
        [f] if f.as_slice() == b"FlateDecode" || f.as_slice() == b"Fl" => {
            let data = inflate(&s.content, MAX_SAMPLE_BYTES + h as u64)?;
            let params = match get(doc, &s.dict, b"DecodeParms") {
                Some(Object::Dictionary(d)) => Some(d),
                Some(Object::Array(a)) => a.first().and_then(|o| match deref(doc, o) {
                    Object::Dictionary(d) => Some(d),
                    _ => None,
                }),
                _ => None,
            };
            match params.and_then(|p| int(doc, p, b"Predictor")).unwrap_or(1) {
                1 => data,
                p if p >= 10 => unpredict(&data, row_bytes, (comps * bpc).div_ceil(8).max(1))?,
                _ => return None,
            }
        }
        _ => return None,
    };
    if raw.len() < need {
        return None;
    }
    let mut out = Vec::with_capacity(w * h * comps);
    for y in 0..h {
        let row = &raw[y * row_bytes..(y + 1) * row_bytes];
        match bpc {
            8 => out.extend_from_slice(&row[..w * comps]),
            16 => out.extend(row.chunks(2).take(w * comps).map(|c| c[0])),
            1 | 2 | 4 => {
                let max = (1u16 << bpc) - 1;
                for i in 0..w * comps {
                    let bit = i * bpc;
                    let byte = row[bit / 8];
                    let v = (u16::from(byte) >> (8 - bpc - bit % 8)) & max;
                    out.push((v * 255 / max) as u8);
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

/// The alpha of a soft mask stream, scaled to `w` by `h`.
fn soft_mask(doc: &Document, dict: &Dictionary, w: usize, h: usize) -> Option<Vec<u8>> {
    let Some(Object::Stream(m)) = get(doc, dict, b"SMask") else {
        return None;
    };
    let mw = usize::try_from(int(doc, &m.dict, b"Width")?).ok()?;
    let mh = usize::try_from(int(doc, &m.dict, b"Height")?).ok()?;
    let bpc = usize::try_from(int(doc, &m.dict, b"BitsPerComponent").unwrap_or(8)).ok()?;
    if mw == 0 || mh == 0 || (mw as u64) * (mh as u64) > MAX_PIXELS {
        return None;
    }
    let a = samples(doc, m, mw, mh, 1, bpc)?;
    if (mw, mh) == (w, h) {
        return Some(a);
    }
    let img = image::GrayImage::from_raw(mw as u32, mh as u32, a)?;
    let scaled = image::imageops::resize(
        &img,
        w as u32,
        h as u32,
        image::imageops::FilterType::Triangle,
    );
    Some(scaled.into_raw())
}

/// The picture `s` holds, as a JPEG or a PNG.
pub(super) fn decode(doc: &Document, s: &Stream) -> Option<Picture> {
    let d = &s.dict;
    if matches!(get(doc, d, b"ImageMask"), Some(Object::Boolean(true))) {
        return None;
    }
    let w = usize::try_from(int(doc, d, b"Width")?).ok()?;
    let h = usize::try_from(int(doc, d, b"Height")?).ok()?;
    if w == 0 || h == 0 || (w as u64) * (h as u64) > MAX_PIXELS {
        return None;
    }
    let fs = filters(doc, d);
    if fs
        .last()
        .is_some_and(|f| f.as_slice() == b"DCTDecode" || f.as_slice() == b"DCT")
    {
        if fs.len() != 1 || s.content.len() as u64 > MAX_SAMPLE_BYTES {
            return None;
        }
        let jpeg = &s.content;
        // A CMYK JPEG, or one with a soft mask, is made a PNG; Word shows the
        // others as they are.
        let cmyk = matches!(
            get(doc, d, b"ColorSpace").and_then(|c| base_space(doc, c)),
            Some(Space::Cmyk)
        );
        let masked = get(doc, d, b"SMask").is_some();
        if !cmyk && !masked {
            return Some(Picture {
                mime: "image/jpeg",
                bytes: jpeg.clone(),
            });
        }
        let img = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).ok()?;
        let mut rgba = img.to_rgba8();
        if cmyk && is_adobe_inverted(jpeg) {
            // Adobe's CMYK JPEGs store their samples inverted, so what the
            // decoder made of them is a negative.
            for p in rgba.pixels_mut() {
                for c in 0..3 {
                    p[c] = 255 - p[c];
                }
            }
        }
        if let Some(alpha) = soft_mask(doc, d, rgba.width() as usize, rgba.height() as usize) {
            for (p, a) in rgba.pixels_mut().zip(alpha) {
                p[3] = a;
            }
        }
        return png(image::DynamicImage::ImageRgba8(rgba));
    }
    let space = base_space(doc, get(doc, d, b"ColorSpace")?)?;
    let bpc = usize::try_from(int(doc, d, b"BitsPerComponent").unwrap_or(8)).ok()?;
    let comps = space.components();
    let raw = samples(
        doc,
        s,
        w,
        h,
        comps,
        if matches!(space, Space::Indexed(_)) {
            8.min(bpc)
        } else {
            bpc
        },
    )?;
    // An indexed picture's samples are palette entries, not scaled colours.
    let raw = if let (Space::Indexed(_), true) = (&space, bpc < 8) {
        let max = (1u16 << bpc) - 1;
        raw.into_iter()
            .map(|v| (u16::from(v) * max / 255) as u8)
            .collect()
    } else {
        raw
    };
    let inverted = matches!(
        get(doc, d, b"Decode"),
        Some(Object::Array(a)) if a.len() >= 2 && matches!((deref(doc, &a[0]), deref(doc, &a[1])), (Object::Integer(1), Object::Integer(0)))
    );
    let mut rgb = Vec::with_capacity(w * h * 3);
    for px in raw.chunks(comps).take(w * h) {
        let c: Vec<u8> = if inverted && !matches!(space, Space::Indexed(_)) {
            px.iter().map(|v| 255 - v).collect()
        } else {
            px.to_vec()
        };
        rgb.extend_from_slice(&to_rgb(&space, &c));
    }
    let img = image::RgbImage::from_raw(w as u32, h as u32, rgb)?;
    match soft_mask(doc, d, w, h) {
        Some(alpha) => {
            let mut rgba = image::DynamicImage::ImageRgb8(img).to_rgba8();
            for (p, a) in rgba.pixels_mut().zip(alpha) {
                p[3] = a;
            }
            png(image::DynamicImage::ImageRgba8(rgba))
        }
        None => png(image::DynamicImage::ImageRgb8(img)),
    }
}

/// Whether a JPEG has Adobe's marker, which CMYK JPEGs carry inverted.
fn is_adobe_inverted(jpeg: &[u8]) -> bool {
    jpeg.windows(6)
        .take(64 * 1024)
        .any(|w| w == b"Adobe\0" || &w[..5] == b"Adobe")
}

/// `pic` drawn `alpha` opaque: a picture with no see-through parts faded
/// into white, as it shows on a white page, and one with them that much
/// more see-through.
pub(super) fn faded(pic: &Picture, alpha: f32) -> Option<Picture> {
    // A picture too big to remake in good time is left as it is.
    let (w, h) = image::ImageReader::new(Cursor::new(&pic.bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    if u64::from(w) * u64::from(h) > MAX_FADED_PIXELS {
        return None;
    }
    let img = image::load_from_memory(&pic.bytes).ok()?;
    let a = alpha.clamp(0.0, 1.0);
    if img.color().has_alpha() {
        let mut rgba = img.to_rgba8();
        for p in rgba.pixels_mut() {
            p.0[3] = (f32::from(p.0[3]) * a).round() as u8;
        }
        png(image::DynamicImage::ImageRgba8(rgba))
    } else {
        let mut rgb = img.to_rgb8();
        for p in rgb.pixels_mut() {
            for c in &mut p.0 {
                *c = (255.0 - a * (255.0 - f32::from(*c))).round() as u8;
            }
        }
        png(image::DynamicImage::ImageRgb8(rgb))
    }
}

fn png(img: image::DynamicImage) -> Option<Picture> {
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(Picture {
        mime: "image/png",
        bytes: out.into_inner(),
    })
}
