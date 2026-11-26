//! PDF output, made in process by Typst.
//!
//! [`to_pdf`] writes Typst markup from a [`Document`], compiles it against the
//! fonts that Windows has installed, and writes the PDF. The compiler can read
//! only the generated page and the document's own pictures, and the same
//! document gives the same bytes.

mod fonts;
mod markup;
mod tables;
mod world;

use typst::foundations::Smart;
use typst_layout::PagedDocument;
use typst_pdf::PdfOptions;

use crate::error::{Error, Result};
use crate::model::{Document, Media};
use fonts::Fonts;
use markup::Fnv;
use world::KilnWorld;

/// The stack that the compiler and the PDF writer run on. Typst recurses
/// once per level of nesting, so it is not left to the caller's thread.
const STACK_BYTES: usize = 256 * 1024 * 1024;

/// What the caller is told when no font is installed, in the words of a
/// writer's error: "Couldn't write the PDF: ...".
const NO_FONTS: &str = "Windows has no font that Kiln can use.";

/// What the caller is told when Typst cannot lay a document out. The
/// compiler's own wording is not passed on.
const CANNOT_LAY_OUT: &str = "Kiln couldn't lay out this document as a PDF.";

/// Writes `doc` as a PDF. `cancel` is read before the layout and before the
/// file is written; the layout itself cannot be interrupted, and the limits in
/// [`crate::limits`] bound its time. A document with more table cells than
/// [`crate::limits::MAX_PDF_CELLS`] is `TooLarge`, and a PC with no installed
/// font is `Unsupported`.
///
/// Text in a right-to-left script is drawn correctly, but the PDF keeps its
/// glyphs in drawing order, so a program that extracts the text gets such a
/// run back reversed. The `lang` of a code block is ignored: code is set in
/// the code font without colours.
pub fn to_pdf(doc: &Document, cancel: &dyn Fn() -> bool) -> Result<Vec<u8>> {
    to_pdf_reporting(doc, cancel).map(|(bytes, _)| bytes)
}

/// [`to_pdf`], and the number of pictures that were left out, their alt text
/// kept, because the document's pictures went past the budgets in
/// [`crate::limits`]. A picture is scaled to the size it is shown at, at
/// [`crate::limits::PDF_PICTURE_DPI`], before it counts against them.
pub fn to_pdf_reporting(doc: &Document, cancel: &dyn Fn() -> bool) -> Result<(Vec<u8>, usize)> {
    to_pdf_with(doc, cancel, fonts::installed())
}

fn to_pdf_with(
    doc: &Document,
    cancel: &dyn Fn() -> bool,
    fonts: &'static Fonts,
) -> Result<(Vec<u8>, usize)> {
    if cancel() {
        return Err(Error::Cancelled);
    }
    if fonts.is_empty() {
        return Err(Error::Unsupported(NO_FONTS.to_string()));
    }
    let made = markup::generate(doc, cancel)?;
    let bytes = compile_and_write(&made.source, &doc.media, &made.scaled, fonts, cancel)?;
    Ok((bytes, made.left_out))
}

/// The Typst markup that [`to_pdf`] compiles for `doc`. It serves the tests
/// and the fuzz targets.
#[doc(hidden)]
pub fn typst_markup(doc: &Document) -> Result<String> {
    markup::generate(doc, &|| false).map(|made| made.source)
}

/// Compiles `source` in the same world as [`to_pdf`] and writes the PDF. It
/// serves the tests that show what the world refuses.
#[doc(hidden)]
pub fn compile_source(source: &str, doc: &Document, cancel: &dyn Fn() -> bool) -> Result<Vec<u8>> {
    if cancel() {
        return Err(Error::Cancelled);
    }
    compile_and_write(
        source,
        &doc.media,
        &std::collections::HashMap::new(),
        fonts::installed(),
        cancel,
    )
}

fn compile_and_write(
    source: &str,
    media: &Media,
    scaled: &std::collections::HashMap<u32, Vec<u8>>,
    fonts: &'static Fonts,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<u8>> {
    let world = KilnWorld::new(source.to_string(), media, scaled, fonts);
    let paged = on_big_stack(|| compile(&world))??;
    if cancel() {
        return Err(Error::Cancelled);
    }
    let options = PdfOptions {
        ident: Smart::Custom(identifier(source, media, scaled)),
        creator: Smart::Custom(Some("Kiln".to_string())),
        timestamp: None,
        ..PdfOptions::default()
    };
    on_big_stack(|| typst_pdf::pdf(&paged, &options).map_err(|errors| damaged(errors.first())))?
}

fn compile(world: &KilnWorld<'_>) -> Result<PagedDocument> {
    let typst::diag::Warned { output, .. } = typst::compile::<PagedDocument>(world);
    output.map_err(|errors| damaged(errors.first()))
}

/// The error for a failed layout. Typst's own message goes to the debug log
/// only, in a debug build.
fn damaged(first: Option<&typst::diag::SourceDiagnostic>) -> Error {
    #[cfg(debug_assertions)]
    if let Some(d) = first {
        eprintln!("kiln-doc: Typst: {}", d.message);
    }
    #[cfg(not(debug_assertions))]
    let _ = first;
    Error::Damaged(CANNOT_LAY_OUT.to_string())
}

/// A name for the document, from its content, so that the same document is
/// the same PDF.
fn identifier(
    source: &str,
    media: &Media,
    scaled: &std::collections::HashMap<u32, Vec<u8>>,
) -> String {
    let mut h = Fnv::new();
    h.update(source.as_bytes());
    for item in media.items() {
        h.update(&item.id.0.to_le_bytes());
        h.update(item.mime.as_bytes());
        h.update(scaled.get(&item.id.0).map_or(&item.bytes[..], |s| &s[..]));
    }
    format!("kiln-{:016x}", h.finish())
}

/// Runs `f` on a thread with a large stack. A panic inside it is an error and
/// not a crash.
fn on_big_stack<T: Send>(f: impl FnOnce() -> T + Send) -> Result<T> {
    std::thread::scope(|scope| {
        let handle = std::thread::Builder::new()
            .stack_size(STACK_BYTES)
            .spawn_scoped(scope, f)?;
        handle
            .join()
            .map_err(|_| Error::Damaged(CANNOT_LAY_OUT.to_string()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_installed_font_is_unsupported() {
        let none: &'static Fonts = Box::leak(Box::new(Fonts::none()));
        let doc = Document::default();
        match to_pdf_with(&doc, &|| false, none) {
            Err(Error::Unsupported(m)) => assert_eq!(m, NO_FONTS),
            other => panic!("expected Unsupported, got {:?}", other.map(|b| b.0.len())),
        }
    }
}
