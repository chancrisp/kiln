//! Run these short inspections apart from the large document and image
//! stress tests. Inspection has a two-second deadline for each stage.
//! A busy test process can otherwise lose the page count of a valid PDF.

#[path = "pdfs/forms.rs"]
mod forms;
#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use forms::{chain_pdf, helvetica, one_page, put_form, xobjects, Ending};
use kiln_core::{inspect, CancelToken, Error, Facts, Kiln, Options, PdfFacts};
use lopdf::{dictionary, Document, Object, Stream};
use support::{files_in, on_parser};

const SELF_REFERENCE: &str = "This PDF's pages refer to themselves, so Kiln can't read its text.";

/// `inspect` reads one PDF at a time, so tests that call it take turns.
static PDF: Mutex<()> = Mutex::new(());

fn one_pdf_at_a_time() -> MutexGuard<'static, ()> {
    PDF.lock().unwrap_or_else(|e| e.into_inner())
}

fn convert_to_txt(pdf: &Path) -> kiln_core::Result<PathBuf> {
    let pdf = pdf.to_path_buf();
    on_parser(move || Kiln::new().convert(&pdf, "txt", &Options::default()))
}

fn facts_of(pdf: &Path) -> Facts {
    inspect(&Kiln::new(), pdf, &Options::default(), &CancelToken::new()).expect("a PDF has facts")
}

/// What `inspect` finds in a PDF of one page whose text Kiln can't read.
const UNREADABLE: PdfFacts = PdfFacts {
    pages: 1,
    has_text: Some(false),
};

#[test]
fn a_form_that_draws_itself_is_refused() {
    let _turn = one_pdf_at_a_time();
    let dir = tempfile::tempdir().unwrap();
    let pdf = dir.path().join("loop.pdf");
    chain_pdf(&pdf, 1, Ending::Itself);

    let err = convert_to_txt(&pdf).unwrap_err();
    assert!(matches!(err, Error::Unsafe(_)), "{err:?}");
    assert_eq!(err.to_string(), SELF_REFERENCE);
    assert_eq!(files_in(dir.path()), ["loop.pdf"], "no output was left");

    // Its facts are still read: the page count is there, and the first page
    // gives no text.
    assert_eq!(facts_of(&pdf).pdf, Some(UNREADABLE));
}

#[test]
fn forms_that_draw_each_other_are_refused() {
    let _turn = one_pdf_at_a_time();
    let dir = tempfile::tempdir().unwrap();
    let pdf = dir.path().join("pair.pdf");
    // The page draws the first form, which draws the second, which draws
    // itself.
    chain_pdf(&pdf, 2, Ending::Itself);
    let err = convert_to_txt(&pdf).unwrap_err();
    assert_eq!(err.to_string(), SELF_REFERENCE);

    // The second draws the first back.
    let mut doc = Document::with_version("1.7");
    let (a, b) = (doc.new_object_id(), doc.new_object_id());
    put_form(&mut doc, a, "Form", Some(xobjects(&[b]).into()), "/F1 Do");
    put_form(&mut doc, b, "Form", Some(xobjects(&[a]).into()), "/F1 Do");
    let pdf = dir.path().join("ring.pdf");
    one_page(doc, &pdf, xobjects(&[a]).into(), "/F1 Do");
    let err = convert_to_txt(&pdf).unwrap_err();
    assert_eq!(err.to_string(), SELF_REFERENCE);
}

#[test]
fn forms_nested_33_deep_are_refused_and_32_are_read() {
    let _turn = one_pdf_at_a_time();
    let dir = tempfile::tempdir().unwrap();

    let deep = dir.path().join("deep-33.pdf");
    chain_pdf(&deep, 33, Ending::Text);
    let err = convert_to_txt(&deep).unwrap_err();
    assert!(matches!(err, Error::Unsafe(_)), "{err:?}");
    assert_eq!(err.to_string(), SELF_REFERENCE);
    assert!(
        !dir.path().join("deep-33.txt").exists(),
        "a refused file leaves no text"
    );

    let fine = dir.path().join("deep-32.pdf");
    chain_pdf(&fine, 32, Ending::Text);
    let out = convert_to_txt(&fine).unwrap();
    let text = fs::read_to_string(&out).unwrap();
    assert!(text.contains("Deep text"), "{text:?}");
}

/// A form with no resources of its own is drawn with the page's, so it can
/// draw itself by naming itself there. Whatever the form says it is, the
/// reader draws it all the same.
#[test]
fn a_form_without_resources_that_draws_itself_is_refused() {
    let _turn = one_pdf_at_a_time();
    let dir = tempfile::tempdir().unwrap();
    for subtype in ["Form", "Image", "Unknown"] {
        let mut doc = Document::with_version("1.7");
        let form = doc.new_object_id();
        put_form(&mut doc, form, subtype, None, "/F1 Do");
        let pdf = dir.path().join(format!("{subtype}.pdf"));
        one_page(doc, &pdf, xobjects(&[form]).into(), "/F1 Do");

        let err = convert_to_txt(&pdf).unwrap_err();
        assert!(matches!(err, Error::Unsafe(_)), "{subtype}: {err:?}");
        assert_eq!(err.to_string(), SELF_REFERENCE, "{subtype}");
    }
}

/// A page that is its own ancestor in the page tree, with no resources or
/// media box of its own to find before the loop.
#[test]
fn a_page_that_is_its_own_parent_is_refused() {
    let _turn = one_pdf_at_a_time();
    let dir = tempfile::tempdir().unwrap();
    let pdf = dir.path().join("parent.pdf");
    let mut doc = Document::with_version("1.7");
    let pages = doc.new_object_id();
    let page = doc.new_object_id();
    let contents = doc.add_object(Stream::new(dictionary! {}, b"q Q".to_vec()));
    doc.objects.insert(
        page,
        Object::Dictionary(dictionary! {
            "Type" => "Page",
            "Parent" => page,
            "Contents" => contents,
        }),
    );
    doc.objects.insert(
        pages,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Count" => 1,
            "Kids" => vec![Object::Reference(page)],
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", catalog);
    doc.save(&pdf).unwrap();

    let err = convert_to_txt(&pdf).unwrap_err();
    assert!(matches!(err, Error::Unsafe(_)), "{err:?}");
    assert_eq!(err.to_string(), SELF_REFERENCE);
    assert_eq!(facts_of(&pdf).pdf, Some(UNREADABLE));
}

/// PDFs that list a form where it could loop, and never draw it that way,
/// are ordinary: some makers give every form the page's own resources, and
/// some give none.
#[test]
fn forms_that_only_share_the_pages_resources_are_read() {
    let _turn = one_pdf_at_a_time();
    let dir = tempfile::tempdir().unwrap();
    let mut doc = Document::with_version("1.7");
    let font = helvetica(&mut doc);
    let (bare, sharing) = (doc.new_object_id(), doc.new_object_id());
    // The resources every form and the page use: they name both forms and
    // the font. The shared dictionary is one object, as makers write it.
    let shared = doc.new_object_id();
    let mut resources = xobjects(&[bare, sharing]);
    resources.set("Font", dictionary! { "T1" => font });
    doc.objects.insert(shared, Object::Dictionary(resources));
    put_form(
        &mut doc,
        bare,
        "Form",
        None,
        "BT /T1 12 Tf 10 100 Td (Bare form) Tj ET",
    );
    put_form(
        &mut doc,
        sharing,
        "Form",
        Some(Object::Reference(shared)),
        "BT /T1 12 Tf 10 50 Td (Sharing form) Tj ET",
    );
    let pdf = dir.path().join("shared.pdf");
    one_page(doc, &pdf, Object::Reference(shared), "/F1 Do /F2 Do");

    let out = convert_to_txt(&pdf).unwrap();
    let text = fs::read_to_string(&out).unwrap();
    assert!(
        text.contains("Bare form") && text.contains("Sharing form"),
        "{text:?}"
    );
    assert_eq!(
        facts_of(&pdf).pdf,
        Some(PdfFacts {
            pages: 1,
            has_text: Some(true),
        })
    );
}
