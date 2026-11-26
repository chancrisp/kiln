//! Every fuzz target body over the repository's fixtures, cut short and
//! damaged in a few ways. Each must return, whatever it is given.

use std::path::Path;

use kiln_doc::fuzzing;

type Body = fn(&[u8]);

const BODIES: [(&str, Body); 12] = [
    ("docx", fuzzing::docx),
    ("odt", fuzzing::odt),
    ("rtf", fuzzing::rtf),
    ("html", fuzzing::html),
    ("md", fuzzing::md),
    ("epub", fuzzing::epub),
    ("mobi", fuzzing::mobi),
    ("xlsx", fuzzing::xlsx),
    ("ods", fuzzing::ods),
    ("csv", fuzzing::csv),
    ("typst_markup", fuzzing::typst_markup),
    ("pdf_read", fuzzing::pdf_read),
];

fn fixtures() -> Vec<(String, Vec<u8>)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let wanted = [
            "md", "html", "docx", "odt", "rtf", "txt", "epub", "mobi", "xlsx", "ods", "csv", "xls",
        ]
        .iter()
        .any(|e| name == format!("sample.{e}"))
            || name == "two-sheets.xlsx"
            || name == "trip-plan.pdf"
            || name == "sample.pdf";
        if wanted {
            out.push((name, std::fs::read(&path).unwrap()));
        }
    }
    assert!(out.len() >= 12, "only {} fixtures", out.len());
    out
}

/// Each body takes every fixture whole, so a body fed another type's bytes
/// refuses them without a panic.
#[test]
fn every_body_takes_every_fixture() {
    for (_, bytes) in fixtures() {
        for (body_name, body) in BODIES {
            if body_name == "typst_markup" && bytes.len() > 4096 {
                continue;
            }
            body(&bytes);
        }
    }
}

/// A body takes a fixture cut short and with its bytes changed.
#[test]
fn every_body_takes_damaged_fixtures() {
    for (name, bytes) in fixtures() {
        let own = name.rsplit('.').next().unwrap();
        for (body_name, body) in BODIES {
            if body_name != own && !(own == "xls" || own == "txt") {
                continue;
            }
            for cut in [0, 1, bytes.len() / 3, bytes.len() / 2, bytes.len() - 1] {
                body(&bytes[..cut.min(bytes.len())]);
            }
            let mut flipped = bytes.clone();
            for i in (0..flipped.len()).step_by(37) {
                flipped[i] ^= 0x5a;
            }
            body(&flipped);
        }
    }
}

/// Bytes that build every kind of block and inline, then a PDF from them.
#[test]
fn typst_markup_builds_pdfs_from_bytes() {
    let mut seed = 0x2545_f491_u32;
    for round in 0..6 {
        let data: Vec<u8> = (0..(64 + round * 200))
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                (seed >> 8) as u8
            })
            .collect();
        fuzzing::typst_markup(&data);
    }
    fuzzing::typst_markup(&[]);
}
