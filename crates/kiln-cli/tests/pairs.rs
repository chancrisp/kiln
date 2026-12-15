//! One `kiln convert` run for every pair in formats.toml, checking the
//! output's type and basic properties.
//!
//! Types no free tool can write (camera RAW, Pages, Visio and the like)
//! are tested only when KILN_EXTRA_SAMPLES names a folder holding a
//! sample of each; see tests/support.

#[path = "../../../tests/support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::sync::Mutex;
use std::thread;
use std::time::Instant;

use assert_cmd::Command;
use kiln_core::Registry;
use support::{assert_converted, external_sample, paged, sample_for, stage, EXTERNAL};

#[test]
fn every_supported_pair_converts() {
    let all: Vec<(String, String)> = Registry::builtin()
        .pairs()
        .map(|(f, t, _)| (f.ext.clone(), t.ext.clone()))
        .collect();
    assert!(all.len() > 1000, "only {} pairs", all.len());
    let skipped: Vec<String> = EXTERNAL
        .iter()
        .filter(|e| external_sample(e).is_none())
        .map(|e| e.to_uppercase())
        .collect();
    if !skipped.is_empty() {
        eprintln!(
            "No samples for {}; set KILN_EXTRA_SAMPLES to test them.",
            skipped.join(", ")
        );
    }
    let pairs: Vec<(String, String)> = all
        .into_iter()
        .filter(|(from, _)| !EXTERNAL.contains(&from.as_str()) || external_sample(from).is_some())
        .collect();
    run_pairs(pairs, &[]);
}

/// Every pair whose steps can all be done by Kiln's own document engine,
/// converted with the helper apps hidden: none of them needs Pandoc,
/// LibreOffice, Calibre or Office installed.
#[test]
fn every_kiln_pair_converts_without_helpers() {
    // KILN_TEST_NO_HELPERS is read only by a debug or test-hooks build. In a
    // release build it would be ignored and the helpers would do the work.
    if !cfg!(debug_assertions) {
        eprintln!("Skipped: KILN_TEST_NO_HELPERS has no effect in a release build.");
        return;
    }
    let pairs: Vec<(String, String)> = Registry::builtin()
        .pairs()
        .filter(|(_, _, steps)| {
            !steps.is_empty() && steps.iter().all(|s| s.backends().any(|b| b == "doc"))
        })
        .map(|(f, t, _)| (f.ext.clone(), t.ext.clone()))
        .filter(|(from, _)| !EXTERNAL.contains(&from.as_str()) || external_sample(from).is_some())
        .collect();
    assert!(pairs.len() > 50, "only {} pairs", pairs.len());
    run_pairs(pairs, &[("KILN_TEST_NO_HELPERS", "1")]);
}

/// Converts each pair with `kiln convert`, `envs` set for the run, and checks
/// what it wrote. Prints a timing line, then fails listing every pair that
/// didn't convert.
fn run_pairs(pairs: Vec<(String, String)>, envs: &[(&str, &str)]) {
    let started = Instant::now();
    let total = pairs.len();
    let queue = Mutex::new(pairs);
    let failures = Mutex::new(Vec::new());
    let workers = thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(8);

    thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let Some((from, to)) = queue.lock().unwrap().pop() else {
                    break;
                };
                let result = std::panic::catch_unwind(|| {
                    let sample = external_sample(&from).unwrap_or_else(|| sample_for(&from));
                    let (dir, input) = stage(&sample);
                    let out = Command::cargo_bin("kiln")
                        .unwrap()
                        .envs(envs.iter().copied())
                        .arg("convert")
                        .arg(&input)
                        .arg(&to)
                        .output()
                        .unwrap();
                    assert!(
                        out.status.success(),
                        "stderr: {}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                    let stem = input.file_stem().unwrap().to_string_lossy().into_owned();
                    let written: Vec<PathBuf> = String::from_utf8_lossy(&out.stdout)
                        .lines()
                        .map(PathBuf::from)
                        .collect();
                    match written.as_slice() {
                        [one] => assert_eq!(*one, dir.path().join(format!("{stem}.{to}"))),
                        sheets if from == "numbers" && to == "csv" && sheets.len() > 1 => {
                            // An external Numbers workbook can yield several named sheets.
                            let mut names = std::collections::HashSet::new();
                            let prefix = format!("{stem}-");
                            for path in sheets {
                                assert_eq!(path.parent(), Some(dir.path()));
                                let name = path.file_name().unwrap().to_str().unwrap();
                                let sheet = name
                                    .strip_prefix(&prefix)
                                    .and_then(|s| s.strip_suffix(".csv"))
                                    .expect("expected workbook-sheet.csv");
                                assert!(!sheet.trim().is_empty());
                                assert!(names.insert(sheet.to_lowercase()), "duplicate {name}");
                            }
                        }
                        many => {
                            assert!(
                                paged(&from) && many.len() > 1,
                                "{from} wrote {} files",
                                many.len()
                            );
                            let unit = if matches!(from.as_str(), "pptx" | "ppt" | "odp" | "key") {
                                "slide"
                            } else {
                                "page"
                            };
                            for (n, path) in many.iter().enumerate() {
                                let name = format!("{stem} {unit} {}.{to}", n + 1);
                                assert_eq!(*path, dir.path().join(name));
                            }
                        }
                    }
                    for path in &written {
                        assert_converted(path, Some(&from), &to);
                    }
                });
                if let Err(e) = result {
                    let msg = e
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                        .unwrap_or_default();
                    failures
                        .lock()
                        .unwrap()
                        .push(format!("{from} -> {to}: {msg}"));
                }
            });
        }
    });

    let mut failures = failures.into_inner().unwrap();
    failures.sort();
    // On a CI runner, a pair that needs what the runner lacks is skipped and
    // listed, not failed: Calibre isn't installed there, and without Media
    // Foundation's codecs (KILN_CI_NO_MF=1) Kiln says the Media Feature Pack
    // is missing. Anywhere else these fail as any other pair does.
    let mut lacking: Vec<&str> = Vec::new();
    if std::env::var_os("CI").is_some() {
        lacking.push("Calibre isn't installed.");
    }
    if std::env::var_os("KILN_CI_NO_MF").is_some_and(|v| v == "1") {
        lacking.push("Needs Windows' Media Feature Pack, which isn't installed.");
    }
    // A server image without Windows' Dolby Digital encoder
    // (KILN_CI_NO_AC3_ENC=1) can't write AC3, and doesn't read the AC3
    // sample either.
    let no_ac3 = std::env::var_os("KILN_CI_NO_AC3_ENC").is_some_and(|v| v == "1");
    let ac3_pair = |f: &str| {
        (f.starts_with("ac3 -> ") || f.contains(" -> ac3:"))
            && f.contains("Needs Windows' Media Feature Pack, which isn't installed.")
    };
    let (skipped, mut failures): (Vec<String>, Vec<String>) = failures
        .into_iter()
        .partition(|f| lacking.iter().any(|m| f.contains(m)) || (no_ac3 && ac3_pair(f)));
    if !skipped.is_empty() {
        eprintln!(
            "pairs: {} skipped, as this runner lacks what they need:",
            skipped.len()
        );
        for s in &skipped {
            eprintln!("  {}", s.trim_end());
        }
    }
    failures.sort();
    eprintln!(
        "pairs: {total} pairs, {} failures, {:.1} s",
        failures.len(),
        started.elapsed().as_secs_f64()
    );
    assert!(
        failures.is_empty(),
        "{} of {} pairs failed:\n{}",
        failures.len(),
        total,
        failures.join("\n")
    );
}
