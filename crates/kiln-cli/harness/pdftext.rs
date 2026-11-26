//! The text of a PDF, a line at a time.
//!
//! `pdf-extract` reads the PDF, but its own plain-text writer starts a new
//! line only when the next glyph is a line and a half away, so a heading and
//! the paragraph under it run together ("fixtureA"). This writer starts one
//! whenever the baseline moves by half a line.

use std::path::Path;

use pdf_extract::{output_doc, MediaBox, OutputDev, OutputError, Transform};

#[derive(Default)]
struct Lines {
    text: String,
    last_end: f64,
    last_y: f64,
    started: bool,
}

type ArtBox = (f64, f64, f64, f64);

impl OutputDev for Lines {
    fn begin_page(&mut self, _: u32, _: &MediaBox, _: Option<ArtBox>) -> Result<(), OutputError> {
        self.text.push('\n');
        self.started = false;
        Ok(())
    }

    fn end_page(&mut self) -> Result<(), OutputError> {
        Ok(())
    }

    fn output_character(
        &mut self,
        trm: &Transform,
        width: f64,
        _: f64,
        font_size: f64,
        c: &str,
    ) -> Result<(), OutputError> {
        let scale = (trm.m11 * trm.m22 - trm.m12 * trm.m21).abs().sqrt();
        let size = font_size * scale;
        let (x, y) = (trm.m31, trm.m32);
        if self.started {
            if (y - self.last_y).abs() > size * 0.5 {
                self.text.push('\n');
            } else if x > self.last_end + size * 0.1 {
                self.text.push(' ');
            }
        }
        self.text.push_str(c);
        self.started = true;
        self.last_y = y;
        self.last_end = x + width * size;
        Ok(())
    }

    fn begin_word(&mut self) -> Result<(), OutputError> {
        Ok(())
    }

    fn end_word(&mut self) -> Result<(), OutputError> {
        Ok(())
    }

    fn end_line(&mut self) -> Result<(), OutputError> {
        Ok(())
    }
}

/// The text of the PDF at `path`.
pub fn extract(path: &Path) -> Result<String, String> {
    let doc = pdf_extract::Document::load(path).map_err(|e| format!("pdf: {e}"))?;
    let mut out = Lines::default();
    output_doc(&doc, &mut out).map_err(|e| format!("pdf-extract: {e}"))?;
    Ok(out.text)
}
