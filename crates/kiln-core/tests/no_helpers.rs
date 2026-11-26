//! `KILN_TEST_NO_HELPERS` makes the helpers count as absent. It is the only
//! test here, because it changes the environment of the whole process.

use kiln_core::{Availability, Kiln, Options};

#[test]
fn the_helpers_can_all_be_hidden_for_a_test() {
    let opts = Options::default();
    std::env::set_var("KILN_TEST_NO_HELPERS", "1");
    let found = Availability::find(&opts);
    let from_kiln = Kiln::new().availability(&opts);
    std::env::remove_var("KILN_TEST_NO_HELPERS");
    for found in [&found, &from_kiln] {
        for b in ["pandoc", "libreoffice", "calibre", "office"] {
            assert!(!found.has(b), "{b}");
        }
        assert!(found.has("doc"));
        assert!(found.has("image"));
    }
}
