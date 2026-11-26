//! `\pict`: pictures whose bytes are in the file, as hex text or `\bin`.

use super::Rtf;
use crate::media;
use crate::model::Inline;

/// The format that the picture's control word names.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Format {
    /// No word: the bytes are checked for what they are.
    #[default]
    Unknown,
    Png,
    Jpeg,
    /// A format that is not read, such as WMF or EMF.
    Other,
}

#[derive(Debug, Default)]
pub(super) struct PictAcc {
    format: Format,
    pub(super) data: Vec<u8>,
    nibble: Option<u8>,
    goal_w: i32,
    goal_h: i32,
    scale_x: i32,
    scale_y: i32,
    pub(super) alt: String,
    /// The name of the shape property being read.
    pub(super) prop: String,
}

fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

impl PictAcc {
    pub(super) fn reset(&mut self) {
        *self = PictAcc::default();
    }

    /// The raw bytes of a `in` block.
    pub(super) fn raw(&mut self, bytes: &[u8]) {
        if self.format != Format::Other {
            self.data.extend_from_slice(bytes);
        }
    }

    /// Hex text of the picture's bytes.
    pub(super) fn hex(&mut self, bytes: &[u8]) {
        if self.format == Format::Other {
            return;
        }
        for d in bytes.iter().filter_map(|b| hex_digit(*b)) {
            match self.nibble.take() {
                Some(h) => self.data.push(h << 4 | d),
                None => self.nibble = Some(d),
            }
        }
    }
}

impl Rtf<'_> {
    pub(super) fn pict_word(&mut self, name: &str, p: Option<i32>) {
        let pict = &mut self.pict;
        match name {
            "pngblip" => pict.format = Format::Png,
            "jpegblip" => pict.format = Format::Jpeg,
            "emfblip" | "wmetafile" | "dibitmap" | "wbitmap" | "macpict" | "pmmetafile" => {
                pict.format = Format::Other;
            }
            "picwgoal" => pict.goal_w = p.unwrap_or(0),
            "pichgoal" => pict.goal_h = p.unwrap_or(0),
            "picscalex" => pict.scale_x = p.unwrap_or(0),
            "picscaley" => pict.scale_y = p.unwrap_or(0),
            _ => {}
        }
    }

    /// The picture ends: if its bytes are a picture that may enter the
    /// document, it is an inline image.
    pub(super) fn end_pict(&mut self) {
        self.flush_run();
        let pict = std::mem::take(&mut self.pict);
        if pict.format == Format::Other || pict.data.is_empty() || self.gs().hidden {
            return;
        }
        let Some((mime, bytes)) = media::admit(pict.data) else {
            return;
        };
        if mime.starts_with("image/svg") {
            return;
        }
        let name = format!(
            "image{}.{}",
            self.media.items().len() + 1,
            media::extension_for_mime(&mime)
        );
        let id = self.media.add(&mime, bytes, &name);
        let size = |goal: i32, scale: i32| {
            (goal > 0)
                .then(|| goal as f32 / 20.0 * (if scale > 0 { scale } else { 100 }) as f32 / 100.0)
        };
        let image = Inline::Image {
            media: id,
            alt: pict.alt,
            width_pt: size(pict.goal_w, pict.scale_x),
            height_pt: size(pict.goal_h, pict.scale_y),
        };
        self.after_page = false;
        if let Some(ctx) = self.ctxs.last_mut() {
            ctx.inlines.push(image);
        }
    }
}
