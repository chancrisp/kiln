//! Tests of the caps and the cancel poll, which need the crate-private entry
//! point with small caps.

use std::cell::Cell;

use super::read_rtf_with;
use crate::error::Error;
use crate::read::docx::Caps;

fn read(body: &str, blocks: usize, cells: usize) -> crate::error::Result<crate::model::Document> {
    let bytes = format!(r"{{\rtf1\ansi {body}}}");
    read_rtf_with(
        bytes.as_bytes(),
        &|| false,
        Caps {
            blocks,
            cells,
            text: u64::MAX,
        },
    )
}

const PARA: &str = r"a\par ";

#[test]
fn the_block_cap_stops_the_read_at_the_cap() {
    assert!(read(&PARA.repeat(10), 10, 10).is_ok());
    assert!(matches!(
        read(&PARA.repeat(11), 10, 10),
        Err(Error::TooLarge(_))
    ));
    // Headings, rules, page breaks and code lines are blocks too.
    let rules = r"\pard\brdrb\brdrs \par ".repeat(11);
    assert!(matches!(read(&rules, 10, 10), Err(Error::TooLarge(_))));
    let pages = r"\page ".repeat(11);
    assert!(matches!(read(&pages, 10, 10), Err(Error::TooLarge(_))));
    // So are the paragraphs of a note.
    let note = format!(r"a{{\footnote {}}}", PARA.repeat(11));
    assert!(matches!(read(&note, 10, 10), Err(Error::TooLarge(_))));
    // And the items of a list.
    let items = r"\pard\ls1 a\par ".repeat(11);
    assert!(matches!(read(&items, 10, 10), Err(Error::TooLarge(_))));
}

#[test]
fn the_cell_cap_stops_the_read_at_the_cap() {
    let row = r"\trowd\cellx100\pard\intbl a\cell\row ";
    let table = |n: usize| row.repeat(n);
    assert!(read(&table(5), 100, 5).is_ok());
    assert!(matches!(read(&table(6), 100, 5), Err(Error::TooLarge(_))));
    // Empty cells count.
    let empties = |n: usize| format!(r"\trowd\cellx100\cellx200{}\row", r"\cell".repeat(n));
    assert!(read(&empties(5), 100, 5).is_ok());
    assert!(matches!(read(&empties(6), 100, 5), Err(Error::TooLarge(_))));
}

#[test]
fn cancel_is_polled_before_the_body_and_while_it_is_read() {
    let bytes = format!(r"{{\rtf1\ansi {}}}", PARA.repeat(5000)).into_bytes();
    let caps = Caps {
        blocks: 10_000,
        cells: 10_000,
        text: u64::MAX,
    };
    // A poll that answers yes only from its Nth call on.
    let run = |n: usize| {
        let calls = Cell::new(0usize);
        let cancel = || {
            calls.set(calls.get() + 1);
            calls.get() >= n
        };
        let result = read_rtf_with(&bytes, &cancel, caps);
        (result, calls.get())
    };
    // The first poll comes before the first token.
    let (result, calls) = run(1);
    assert!(matches!(result, Err(Error::Cancelled)));
    assert_eq!(calls, 1);
    // The next ones come every 1,024 tokens.
    for n in [2, 3, 5] {
        let (result, calls) = run(n);
        assert!(matches!(result, Err(Error::Cancelled)), "{n}");
        assert_eq!(calls, n);
    }
    // A poll that never says yes reads it all.
    let (result, calls) = run(usize::MAX);
    assert_eq!(result.unwrap().blocks.len(), 5000);
    assert!(calls >= 10, "{calls}");
}

#[test]
fn defined_cells_count_even_when_no_cell_fills_them() {
    let defs = |n: usize| format!(r"\trowd{}\row", r"\cellx1".repeat(n));
    assert!(read(&defs(5), 100, 5).is_ok());
    assert!(matches!(read(&defs(6), 100, 5), Err(Error::TooLarge(_))));
    // Definitions that are repeated for the same row count once.
    let twice = format!(
        r"{}{}\cell\cell\cell\row",
        r"\trowd\cellx1\cellx2\cellx3", r"\trowd\cellx1\cellx2\cellx3"
    );
    assert!(read(&twice, 100, 3).is_ok());
    // Many rows of definitions add up across rows.
    let rows = r"\trowd\cellx1\cellx2\row ".repeat(3);
    assert!(read(&rows, 100, 6).is_ok());
    assert!(matches!(read(&rows, 100, 5), Err(Error::TooLarge(_))));
}

#[test]
fn a_run_of_line_and_page_breaks_is_read_in_linear_time() {
    let body = format!(r"{} x\par", r"\line\page".repeat(20_000));
    let start = std::time::Instant::now();
    let doc = read(&body, 100_000, 10).unwrap();
    assert_eq!(doc.blocks.len(), 20_001);
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
}
