//! A timed-out inspection can keep the process-wide PDF reader busy after
//! this test returns. Run it in its own binary so other tests can still
//! check the page count and text of ordinary PDFs.

#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;

use kiln_core::{inspect, CancelToken, Kiln, Options};
use support::{files_in, fixture, on_parser, stage};

#[test]
fn deep_pdfs_fail_one_job() {
    for name in ["deep-2000.pdf", "deep-30000.pdf"] {
        let (dir, staged) = stage(&fixture(&format!("hostile/{name}")));

        // A checkout that turned the line ends into CRLF would make these
        // fail at the trailer, before the nesting is read, and this test
        // would prove nothing.
        let bytes = fs::read(&staged).unwrap();
        assert!(
            !bytes.windows(2).any(|w| w == b"\r\n"),
            "{name} has CRLF line ends; .gitattributes should keep tests/fixtures/hostile/*.pdf as written"
        );
        // The file reads as a PDF; what is refused is the page nested 2,000
        // or 30,000 deep, which lopdf leaves out, so the document has none.
        let pages =
            on_parser(move || lopdf::Document::load_mem(&bytes).map(|doc| doc.get_pages().len()));
        assert_eq!(pages.map_err(|e| e.to_string()), Ok(0), "{name}");

        let input = staged.clone();
        let result = on_parser(move || Kiln::new().convert(&input, "txt", &Options::default()));
        let err = result.expect_err(&format!("{name} converted"));
        assert!(
            !err.to_string().contains("couldn't be read"),
            "{name} failed before its nesting was read: {err}"
        );
        assert_eq!(files_in(dir.path()), [name], "{name} left something behind");
        // Reading its facts gives some answer, and the process is still here
        // to see it.
        let _ = inspect(
            &Kiln::new(),
            &staged,
            &Options::default(),
            &CancelToken::new(),
        );
    }
}
