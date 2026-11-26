//! A workbook that Kiln's own engine converts, because LibreOffice is not
//! there, says what it leaves out. It is the only test here, because it
//! changes the environment of the whole process.

use std::path::Path;

use kiln_core::{Kiln, Options, KEEPS_VALUES_ONLY};

#[test]
fn a_workbook_converted_without_libreoffice_says_what_it_loses() {
    assert_eq!(
        KEEPS_VALUES_ONLY,
        "Keeps the values; formulas, charts and styles are left out."
    );
    let kiln = Kiln::new();
    let mut opts = Options::default();
    let note = |opts: &Options, input: &str, to: &str| {
        kiln.drops_with(Path::new(input), to, None, opts)
            .contains(&KEEPS_VALUES_ONLY.to_owned())
    };

    // LibreOffice found (any file stands in for it): the helper keeps it all.
    std::env::remove_var("KILN_TEST_NO_HELPERS");
    opts.engines.libreoffice = Some(std::env::current_exe().unwrap());
    assert!(!note(&opts, "a.xlsx", "ods"));
    assert!(!note(&opts, "a.xls", "xlsx"));

    // Helpers hidden: the engine does it.
    std::env::set_var("KILN_TEST_NO_HELPERS", "1");
    for (input, to) in [
        ("a.xlsx", "ods"),
        ("a.ods", "xlsx"),
        ("a.xls", "xlsx"),
        ("a.xls", "ods"),
        ("a.xls", "html"),
        ("a.xlsx", "pdf"),
        ("a.ods", "pdf"),
    ] {
        assert!(note(&opts, input, to), "{input} to {to}");
    }
    // Nothing a helper would keep is lost: CSV holds values anyway, a CSV has
    // no formulas, and documents are not workbooks.
    for (input, to) in [
        ("a.xlsx", "csv"),
        ("a.xls", "csv"),
        ("a.csv", "xlsx"),
        ("a.csv", "pdf"),
        ("a.docx", "pdf"),
        ("a.md", "docx"),
    ] {
        assert!(!note(&opts, input, to), "{input} to {to}");
    }
    std::env::remove_var("KILN_TEST_NO_HELPERS");
}
