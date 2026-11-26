//! Tests of the reader's caps and cancel poll, which need the crate-private
//! entry point.

use std::cell::Cell;

use super::*;
use crate::zipped::Writer;

fn package(body: &str) -> Vec<u8> {
    let content = format!(
        "<office:document-content xmlns:office=\"{OFFICE}\" xmlns:text=\"{TEXT}\" \
         xmlns:table=\"{TABLE}\"><office:body><office:text>{body}</office:text>\
         </office:body></office:document-content>"
    );
    let mut zip = Writer::new();
    zip.deflated("content.xml", content.as_bytes());
    zip.finish()
}

fn read(body: &str, blocks: usize, cells: usize) -> Result<Document> {
    read_odt_with(
        &package(body),
        &|| false,
        Caps {
            blocks,
            cells,
            text: u64::MAX,
        },
    )
}

const PARA: &str = "<text:p>x</text:p>";

#[test]
fn the_block_cap_stops_the_read_at_the_cap() {
    assert_eq!(read(&PARA.repeat(10), 10, 10).unwrap().blocks.len(), 10);
    assert!(matches!(
        read(&PARA.repeat(11), 10, 10),
        Err(Error::TooLarge(_))
    ));
    // Blocks inside a table cell, a list item and a note count too.
    let table = format!(
        "<table:table><table:table-row><table:table-cell>{}</table:table-cell></table:table-row></table:table>",
        PARA.repeat(11)
    );
    assert!(matches!(read(&table, 10, 10), Err(Error::TooLarge(_))));
    let list = format!(
        "<text:list><text:list-item>{}</text:list-item></text:list>",
        PARA.repeat(11)
    );
    assert!(matches!(read(&list, 10, 10), Err(Error::TooLarge(_))));
    let note = format!(
        "<text:p>a<text:note><text:note-body>{}</text:note-body></text:note></text:p>",
        PARA.repeat(11)
    );
    assert!(matches!(read(&note, 10, 10), Err(Error::TooLarge(_))));
    // Empty list items are blocks too, so that a million of them cannot pile up.
    let items = format!("<text:list>{}</text:list>", "<text:list-item/>".repeat(11));
    assert!(matches!(read(&items, 10, 10), Err(Error::TooLarge(_))));
}

#[test]
fn the_cell_cap_stops_the_read_at_the_cap() {
    let cell = "<table:table-cell/>";
    let table = |n: usize| {
        format!(
            "<table:table><table:table-row>{}</table:table-row></table:table>",
            cell.repeat(n)
        )
    };
    assert!(read(&table(5), 100, 5).is_ok());
    assert!(matches!(read(&table(6), 100, 5), Err(Error::TooLarge(_))));
}

#[test]
fn repeated_rows_and_cells_count_toward_the_caps() {
    let rows = |n: usize| {
        format!(
            "<table:table><table:table-row table:number-rows-repeated=\"{n}\">\
             <table:table-cell/><table:table-cell/></table:table-row></table:table>"
        )
    };
    // Two cells a row: five rows are ten cells.
    assert_eq!(read(&rows(5), 100, 10).unwrap().blocks.len(), 1);
    assert!(matches!(read(&rows(6), 100, 10), Err(Error::TooLarge(_))));
    let blocks = |n: usize| {
        format!(
            "<table:table><table:table-row table:number-rows-repeated=\"{n}\">\
             <table:table-cell>{PARA}{PARA}</table:table-cell></table:table-row></table:table>"
        )
    };
    // Each copy holds two paragraphs, and the table is a block of its own.
    assert!(read(&blocks(4), 9, 100).is_ok());
    assert!(matches!(read(&blocks(5), 9, 100), Err(Error::TooLarge(_))));
}

#[test]
fn cancel_is_polled_after_loading_and_while_the_body_is_read() {
    let bytes = package(&PARA.repeat(5000));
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
        let result = read_odt_with(&bytes, &cancel, caps);
        (result, calls.get())
    };
    // The first poll comes once the parts are loaded, before the body.
    let (result, calls) = run(1);
    assert!(matches!(result, Err(Error::Cancelled)));
    assert_eq!(calls, 1);
    // The next ones come from the body reader, every 1,024 steps.
    for n in [2, 3, 5] {
        let (result, calls) = run(n);
        assert!(matches!(result, Err(Error::Cancelled)), "{n}");
        assert_eq!(calls, n);
    }
    // Never asked to stop, the same file reads.
    let (result, calls) = run(usize::MAX);
    assert_eq!(result.unwrap().blocks.len(), 5000);
    assert!(calls > 5, "{calls}");
}

#[test]
fn repeated_rows_and_cells_are_charged_for_the_text_they_copy() {
    let caps = |text| Caps {
        blocks: 1_000_000,
        cells: 1_000_000,
        text,
    };
    let big = "x".repeat(1000);
    let row = format!(
        "<table:table><table:table-row table:number-rows-repeated=\"1000\">\
         <table:table-cell><text:p>{big}</text:p></table:table-cell>\
         </table:table-row></table:table>"
    );
    // 999 copies of 1,000 bytes.
    assert!(read_odt_with(&package(&row), &|| false, caps(999_000)).is_ok());
    assert!(matches!(
        read_odt_with(&package(&row), &|| false, caps(998_999)),
        Err(Error::TooLarge(_))
    ));
    let cell = format!(
        "<table:table><table:table-row>\
         <table:table-cell table:number-columns-repeated=\"1000\"><text:p>{big}</text:p>\
         </table:table-cell></table:table-row></table:table>"
    );
    assert!(matches!(
        read_odt_with(&package(&cell), &|| false, caps(100_000)),
        Err(Error::TooLarge(_))
    ));
}
