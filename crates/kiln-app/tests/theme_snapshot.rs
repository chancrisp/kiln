//! Pins every design token. An accidental palette change fails here.
//! After a deliberate change, run with KILN_UPDATE_SNAPSHOTS=1 and commit
//! the new snapshot alongside a DESIGN.md update.
//!
//! `fluent_tokens.snap` pins the phase 3 look spec's tables, and was
//! written by hand from them, so it checks the code against the spec.

use std::path::Path;

fn check(file: &str, actual: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(file);
    if std::env::var_os("KILN_UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .expect("snapshot missing; run with KILN_UPDATE_SNAPSHOTS=1 to create it")
        .replace("\r\n", "\n");
    if actual != expected {
        let diff: Vec<String> = expected
            .lines()
            .zip(actual.lines())
            .filter(|(e, a)| e != a)
            .map(|(e, a)| format!("- {e}\n+ {a}"))
            .collect();
        panic!(
            "{file} changed:\n{}\n(line counts {} vs {})",
            diff.join("\n"),
            expected.lines().count(),
            actual.lines().count()
        );
    }
}

#[test]
fn fluent_tokens_match_the_look_spec() {
    check("fluent_tokens.snap", &kiln_app::theme::fluent::describe());
}
