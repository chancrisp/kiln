//! Documents and spreadsheets in Kiln's own engine (`kiln-doc`).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kiln_doc::{Document, Workbook};

use crate::converter::{CancelToken, Context, Converter, Progress, Request};
use crate::error::{Error, Result};
use crate::registry::Kind;
use crate::threads::spawn_parser;

/// The id routes use for Kiln's own document engine.
pub(crate) const DOC: &str = "doc";

/// The longest side, in pixels, that an SVG is drawn at when it goes into a
/// file that can't hold an SVG.
const SVG_LONG_SIDE: u32 = 2048;

/// The time all the SVG pictures of one document may take to draw.
const SVG_TIME_BUDGET: Duration = Duration::from_secs(60);

/// What a job says when a PDF left pictures out because the document held
/// more pixels of them than a PDF is laid out with.
pub const PICTURES_LEFT_OUT: &str =
    "Leaves out some pictures: there are too many large ones for a PDF.";

/// The job's note for a PDF that left `left_out` pictures out.
fn pictures_note(left_out: usize) -> Option<&'static str> {
    (left_out > 0).then_some(PICTURES_LEFT_OUT)
}

/// Reads documents and spreadsheets and writes them again in process.
pub struct DocConverter;

impl Converter for DocConverter {
    fn id(&self) -> &'static str {
        DOC
    }

    fn convert(&self, req: &Request<'_>, ctx: &mut Context<'_>) -> Result<()> {
        (ctx.progress)(Progress::Indeterminate);
        let job = Job {
            input: req.input.to_path_buf(),
            output: req.output.to_path_buf(),
            from: req.from.ext.clone(),
            code: req.from.code(),
            to: req.to.ext.clone(),
            to_code: req.to.code(),
            sheets: req.from.kind == Kind::Spreadsheet,
            cancel: ctx.cancel.clone(),
        };
        let input = job.input.clone();
        // A hostile file can nest deeper than a default stack holds, so the
        // engine runs on a parser thread. A panic is a file it couldn't take.
        let worker =
            spawn_parser("kiln-doc", move || job.run()).map_err(|e| Error::io(&input, e))?;
        let note = match worker.join() {
            Ok(done) => done?,
            Err(_) => return Err(stopped(input)),
        };
        if let Some(note) = note {
            (ctx.progress)(Progress::Note(note));
        }
        if ctx.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        (ctx.progress)(Progress::Fraction(1.0));
        Ok(())
    }
}

/// Swaps the SVG pictures of `doc` for PNGs. A cancelled job draws no more,
/// and all the drawings of one document share `budget`: a picture met after
/// it is spent is dropped, with its alternative text kept.
fn rasterise_svgs(doc: &mut Document, cancel: &CancelToken, budget: Duration) {
    let started = Instant::now();
    kiln_doc::media::replace_svgs(doc, &|svg| {
        if cancel.is_cancelled() {
            return None;
        }
        let left = budget
            .checked_sub(started.elapsed())
            .filter(|d| !d.is_zero())?;
        crate::raster::svg_png(svg, SVG_LONG_SIDE, cancel, left)
            .ok()
            .map(|png| ("image/png".to_owned(), png))
    });
}

/// What the engine stopping on `input` is: a file it couldn't take.
fn stopped(input: PathBuf) -> Error {
    Error::Unreadable {
        path: input,
        unsupported: false,
        reason: "the document engine stopped on this file.".to_owned(),
    }
}

/// One conversion, owned so that it can move to the engine's thread.
struct Job {
    input: PathBuf,
    output: PathBuf,
    /// The type of the input and of the output, as the registry names them.
    from: String,
    /// The input's type as people read it, "DOCX".
    code: String,
    to: String,
    /// The output's type as people read it.
    to_code: String,
    /// Whether the input is a spreadsheet.
    sheets: bool,
    cancel: CancelToken,
}

impl Job {
    /// Does the conversion. A sentence for the job's details comes back when
    /// the file has less than the source.
    fn run(&self) -> Result<Option<&'static str>> {
        let cancelled = || self.cancel.is_cancelled();
        if self.sheets {
            let book = kiln_doc::read_book_with(&self.input, &self.from, &cancelled)
                .map_err(|e| self.reading(e))?;
            self.check_cancel()?;
            self.write_book(&book)
        } else {
            let doc = kiln_doc::read_document(&self.input, &self.from, &cancelled)
                .map_err(|e| self.reading(e))?;
            self.check_cancel()?;
            self.write_document(doc)
        }
    }

    fn check_cancel(&self) -> Result<()> {
        if self.cancel.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }

    fn write_book(&self, book: &Workbook) -> Result<Option<&'static str>> {
        if matches!(self.to.as_str(), "pdf" | "html") {
            let doc = kiln_doc::book_as_document(book).map_err(|e| self.reading(e))?;
            return self.write_document(doc);
        }
        let written =
            kiln_doc::write_book(book, &self.to, &self.output).map_err(|e| self.writing(e))?;
        // The job layer finds the files by their numbers.
        for (n, (path, _)) in written.iter().enumerate() {
            debug_assert!(
                written.len() == 1 && *path == self.output
                    || *path == Request::numbered(&self.output, n + 1),
                "{path:?} is not where the job looks"
            );
        }
        if written.len() > 1 {
            // The sheets' names, one a line, in the order of the files.
            let names: String = written
                .iter()
                .map(|(_, name)| format!("{}\n", name.replace(['\r', '\n'], " ")))
                .collect();
            let path = Request::names(&self.output);
            fs::write(&path, names).map_err(|e| Error::io(&path, e))?;
        }
        Ok(None)
    }

    fn write_document(&self, mut doc: Document) -> Result<Option<&'static str>> {
        if doc
            .meta
            .title
            .as_deref()
            .is_none_or(|t| t.trim().is_empty())
        {
            doc.meta.title = self
                .input
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned());
            doc.meta.title_is_fallback = doc.meta.title.is_some();
        }
        if matches!(self.to.as_str(), "docx" | "rtf" | "pdf") {
            rasterise_svgs(&mut doc, &self.cancel, SVG_TIME_BUDGET);
        }
        self.check_cancel()?;
        if self.to == "pdf" {
            kiln_doc::to_pdf_reporting(&doc, &self.output, &|| self.cancel.is_cancelled())
                .map(pictures_note)
        } else {
            kiln_doc::write_document_with(&doc, &self.to, &self.output, &|| {
                self.cancel.is_cancelled()
            })
            .map(|()| None)
        }
        .map_err(|e| self.writing(e))
    }

    fn reading(&self, e: kiln_doc::Error) -> Error {
        use kiln_doc::Error as Doc;
        match e {
            Doc::Damaged(_) | Doc::Unsupported(_) => Error::Unreadable {
                path: self.input.clone(),
                unsupported: matches!(e, Doc::Unsupported(_)),
                reason: e.to_string(),
            },
            other => common(other, &self.input, &self.code),
        }
    }

    fn writing(&self, e: kiln_doc::Error) -> Error {
        use kiln_doc::Error as Doc;
        match e {
            // The writer's own words, without "the file is damaged": the
            // file is the one being made.
            Doc::Damaged(reason) | Doc::Unsupported(reason) => Error::Encode {
                code: self.to_code.clone(),
                reason,
            },
            other => common(other, &self.output, &self.code),
        }
    }
}

/// What the engine's `e` is when it is not about a file's contents: a
/// lock, a limit, a cancel or the disk. `path` is where it was met and
/// `code` the input's type.
fn common(e: kiln_doc::Error, path: &Path, code: &str) -> Error {
    use kiln_doc::Error as Doc;
    match e {
        Doc::Protected => Error::Protected {
            code: code.to_owned(),
        },
        Doc::TooLarge(_) => Error::Unsafe("This file is too large for Kiln to convert.".to_owned()),
        Doc::Cancelled => Error::Cancelled,
        Doc::Io(source) => Error::io(path, source),
        Doc::Damaged(_) | Doc::Unsupported(_) => unreachable!("the callers take these"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pdf_that_left_pictures_out_says_so_and_one_that_did_not_is_silent() {
        assert_eq!(pictures_note(0), None);
        assert_eq!(pictures_note(3), Some(PICTURES_LEFT_OUT));
        assert!(PICTURES_LEFT_OUT.ends_with('.'));
    }

    fn job() -> Job {
        Job {
            input: PathBuf::from("C:/people/me/a.docx"),
            output: PathBuf::from("C:/work/output.odt"),
            from: "docx".into(),
            code: "DOCX".into(),
            to: "odt".into(),
            to_code: "ODT".into(),
            sheets: false,
            cancel: CancelToken::new(),
        }
    }

    #[test]
    fn the_engine_s_failures_become_kilns() {
        use kiln_doc::Error as Doc;
        let job = job();
        let damaged = job.reading(Doc::Damaged("bad zip".into()));
        assert!(
            matches!(&damaged, Error::Unreadable { path, unsupported: false, .. }
                if *path == job.input),
            "{damaged:?}"
        );
        // The message names the file and never its folder.
        assert_eq!(
            damaged.to_string(),
            "Couldn't read a.docx: the file is damaged: bad zip"
        );
        let other = job.reading(Doc::Unsupported("old format".into()));
        assert!(matches!(
            &other,
            Error::Unreadable {
                unsupported: true,
                ..
            }
        ));
        let protected = job.reading(Doc::Protected);
        assert_eq!(
            protected.to_string(),
            "This DOCX is password-protected or copy-protected, so Kiln can't open it."
        );
        let large = job.reading(Doc::TooLarge("it holds too many blocks"));
        assert!(matches!(&large, Error::Unsafe(s)
            if s == "This file is too large for Kiln to convert."));
        assert!(matches!(job.reading(Doc::Cancelled), Error::Cancelled));
        let io = job.reading(Doc::Io(std::io::ErrorKind::NotFound.into()));
        assert!(matches!(&io, Error::Io { path, .. } if *path == job.input));
    }

    #[test]
    fn a_write_that_fails_names_the_output_type_and_no_folder() {
        use kiln_doc::Error as Doc;
        let job = job();
        let e = job.writing(Doc::Damaged("too wide".into()));
        assert!(
            matches!(&e, Error::Encode { code, .. } if code == "ODT"),
            "{e:?}"
        );
        assert!(!e.to_string().contains("work"), "{e}");
    }

    #[test]
    fn a_write_that_fails_does_not_call_the_file_damaged() {
        use kiln_doc::Error as Doc;
        let e = job().writing(Doc::Damaged("Kiln couldn't lay out this document.".into()));
        assert_eq!(
            e.to_string(),
            "Couldn't write the ODT: Kiln couldn't lay out this document."
        );
    }

    fn doc_with_svg() -> Document {
        let mut doc = Document::default();
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>"#;
        let media = doc.media.add("image/svg+xml", svg.to_vec(), "image1.svg");
        doc.blocks = vec![kiln_doc::Block::Paragraph {
            content: vec![kiln_doc::Inline::Image {
                media,
                alt: "a square".into(),
                width_pt: None,
                height_pt: None,
            }],
            align: kiln_doc::Align::Left,
        }];
        doc
    }

    #[test]
    fn an_svg_is_drawn_while_the_budget_lasts() {
        let mut doc = doc_with_svg();
        rasterise_svgs(&mut doc, &CancelToken::new(), Duration::from_secs(60));
        assert_eq!(doc.media.items().len(), 1);
        assert_eq!(doc.media.items()[0].mime, "image/png");
    }

    #[test]
    fn an_svg_after_the_budget_or_a_cancel_is_dropped_with_its_alt_text() {
        let spent = Duration::ZERO;
        let mut doc = doc_with_svg();
        rasterise_svgs(&mut doc, &CancelToken::new(), spent);
        assert!(doc.media.items().is_empty());
        let kiln_doc::Block::Paragraph { content, .. } = &doc.blocks[0] else {
            panic!()
        };
        assert!(matches!(&content[0], kiln_doc::Inline::Text { text, .. } if text == "a square"));

        let cancel = CancelToken::new();
        cancel.cancel();
        let mut doc = doc_with_svg();
        rasterise_svgs(&mut doc, &cancel, Duration::from_secs(60));
        assert!(doc.media.items().is_empty());
    }

    #[test]
    fn an_engine_that_stops_is_not_an_image() {
        let e = stopped(PathBuf::from("C:/people/me/a.docx"));
        assert!(
            matches!(
                &e,
                Error::Unreadable {
                    unsupported: false,
                    ..
                }
            ),
            "{e:?}"
        );
        assert!(!e.to_string().contains("image"), "{e}");
    }
}
