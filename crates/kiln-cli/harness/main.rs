//! The document quality harness: holds Kiln's own document output to Pandoc's
//! and LibreOffice's.
//!
//! `cargo test -p kiln-cli --features harness --test harness`. With
//! `harness = false` there is no libtest, so this file runs its own checks
//! first, converts every pair three ways, writes `report.md` (in
//! `harness` in Cargo's temp folder for tests under the target folder, or
//! `KILN_HARNESS_OUT`)
//! and exits non-zero when a fixture pair misses a gate.
//!
//! Optional settings: `KILN_DOC_CORPUS` (a folder of real files, reported but
//! not gated), `KILN_HARNESS_GEN` (how many generated documents, 20),
//! `KILN_HARNESS_SEED`, and `KILN_HARNESS_FILTER` (only sources whose name
//! holds this text).

mod compare;
mod corpus;
mod pdftext;
mod report;
mod tools;
mod validity;
mod visual;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use compare::{
    count, differences, ratio_of_bags, ratio_of_words, source_holds_structure, words, Feature,
};
use corpus::{is_sheet, Origin, Source};
use report::Row;
use tools::Tools;

/// The text gates on the fixtures.
const GATE_PANDOC: f64 = 0.98;
const GATE_LIBREOFFICE: f64 = 0.95;
const WORKERS: usize = 4;

/// One source to one target, and what each program made of it.
struct Pair {
    src: usize,
    target: &'static str,
    native: Option<PathBuf>,
    pandoc: Option<PathBuf>,
    lo: Option<PathBuf>,
    /// What is wrong with Kiln's output as a file, when LibreOffice would not
    /// open it or the EPUB check failed.
    invalid: Option<String>,
    /// A program was asked for a reference and did not give one.
    pandoc_err: bool,
    lo_err: bool,
    notes: Vec<String>,
}

/// What the analysis needs.
struct Ctx {
    tools: Tools,
    sources: Vec<Source>,
    /// Each source's own text, where Pandoc or a plain read gives one.
    source_text: Vec<Option<String>>,
    /// The phrases a source's text may start with that are not its content.
    decor: Vec<Vec<Vec<String>>>,
    /// The cell text of ODS files, read through LibreOffice.
    ods_text: HashMap<PathBuf, String>,
    report_dir: PathBuf,
    work: PathBuf,
    /// A tool is missing and that is allowed, so a pair may have no reference.
    relaxed: bool,
}

fn main() -> ExitCode {
    compare::self_test();
    let out_dir = std::env::var_os("KILN_HARNESS_OUT").map_or_else(
        || PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("harness"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&out_dir).expect("the report folder is writable");
    let work_dir = tempfile::tempdir().expect("a temp folder");
    let work = work_dir.path().to_path_buf();
    if std::env::var_os("KILN_HARNESS_KEEP").is_some() {
        eprintln!("work folder kept: {}", work.display());
        std::mem::forget(work_dir);
    }
    let tools = Tools::find(&work);
    let mut run_notes = Vec::new();
    match &tools.pandoc {
        Some(p) => run_notes.push(format!("Pandoc: {}", p.display())),
        None => run_notes.push("Pandoc not found: its references are skipped.".to_string()),
    }
    match &tools.soffice {
        Some(p) => run_notes.push(format!("LibreOffice: {}", p.display())),
        None => run_notes.push("LibreOffice not found: its references are skipped.".to_string()),
    }
    // The gates need both programs. With one missing the run does not pass,
    // unless the person running it says that is expected.
    let allow_missing = std::env::var_os("KILN_HARNESS_ALLOW_MISSING").is_some_and(|v| v == "1");
    let missing = tools.pandoc.is_none() || tools.soffice.is_none();
    if missing {
        let banner = if allow_missing {
            "A TOOL IS MISSING (KILN_HARNESS_ALLOW_MISSING=1): the references that need it are skipped and the gates are not complete."
        } else {
            "A TOOL IS MISSING: the gates need Pandoc and LibreOffice, so this run fails. Set KILN_HARNESS_ALLOW_MISSING=1 to run without."
        };
        eprintln!("{banner}");
        run_notes.insert(0, format!("**{banner}**"));
        if tools.pandoc.is_none() && tools.soffice.is_none() {
            return if allow_missing {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
    }

    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut sources = corpus::fixtures(&repo, &work);
    let gen_count = env_num("KILN_HARNESS_GEN", 20);
    if gen_count > 0 {
        let pandoc = |md: &Path, out: &Path| tools.pandoc_convert(md, "markdown", "docx", out);
        let seed = env_num("KILN_HARNESS_SEED", 20_261_113) as u64;
        sources.extend(corpus::generated(
            seed,
            gen_count,
            &work,
            &pandoc,
            &mut run_notes,
        ));
    }
    if let Some(folder) = std::env::var_os("KILN_DOC_CORPUS") {
        let real = corpus::real(Path::new(&folder), &work);
        run_notes.push(format!(
            "{} real files from {}",
            real.len(),
            Path::new(&folder).display()
        ));
        sources.extend(real);
    }
    if let Ok(filter) = std::env::var("KILN_HARNESS_FILTER") {
        sources.retain(|s| s.id.contains(&filter));
    }

    let mut pairs: Vec<Pair> = Vec::new();
    for (i, s) in sources.iter().enumerate() {
        for target in corpus::targets(&s.ext) {
            pairs.push(Pair {
                src: i,
                target,
                native: None,
                pandoc: None,
                lo: None,
                invalid: None,
                pandoc_err: false,
                lo_err: false,
                notes: Vec::new(),
            });
        }
    }
    eprintln!("{} sources, {} pairs", sources.len(), pairs.len());

    let mut ctx = Ctx {
        tools,
        source_text: vec![None; sources.len()],
        decor: sources.iter().map(decor).collect(),
        sources,
        ods_text: HashMap::new(),
        report_dir: out_dir.clone(),
        work,
        relaxed: missing && allow_missing,
    };
    convert_all(&ctx, &mut pairs);
    libreoffice(&ctx, &mut pairs);
    ctx.ods_text = ods_cell_text(&ctx, &pairs);
    let own: Vec<Option<String>> = ctx.sources.iter().map(|s| source_text(&ctx, s)).collect();
    ctx.source_text = own;
    validate(&ctx, &mut pairs);

    eprintln!("comparing");
    let rows = analyse_all(&ctx, &pairs);
    let text = report::render(&rows, &run_notes);
    let report_path = out_dir.join("report.md");
    std::fs::write(&report_path, text).expect("the report is writable");
    eprintln!("report: {}", report_path.display());

    let failed: Vec<&Row> = rows.iter().filter(|r| !r.failures.is_empty()).collect();
    for r in &failed {
        eprintln!("FAIL {}: {}", r.name(), r.failures.join("; "));
    }
    if missing && !allow_missing {
        eprintln!("a tool the gates need is missing");
        ExitCode::FAILURE
    } else if failed.is_empty() {
        eprintln!("every fixture pair passes its gates");
        ExitCode::SUCCESS
    } else {
        eprintln!("{} fixture pairs miss a gate", failed.len());
        ExitCode::FAILURE
    }
}

/// The phrases that may head the text of a source: the title it gives and
/// its sheets' names. The file's name is not one: Kiln keeps it out of the
/// text.
fn decor(src: &Source) -> Vec<Vec<String>> {
    let mut phrases = Vec::new();
    if is_sheet(&src.ext) {
        if let Ok(book) = kiln_doc::read_book(&src.path, &src.ext) {
            phrases.extend(book.sheets.iter().map(|s| words(&s.name)));
        }
    } else if let Ok(doc) = kiln_doc::read_document(&src.path, &src.ext, &|| false) {
        phrases.extend(doc.meta.title.iter().map(|t| words(t)));
    }
    phrases
}

/// The ratio of the words of two texts, once each has lost the phrases that
/// are not content. `bag` ignores the order of the words, and `zeros` the
/// leading zeros of numbers.
fn score(ctx: &Ctx, src: usize, kiln: &str, other: &str, bag: bool, zeros: bool) -> f64 {
    let (mut a, mut b) = (words(kiln), words(other));
    for w in [&mut a, &mut b] {
        compare::strip_phrases(w, &ctx.decor[src]);
        if zeros {
            compare::trim_leading_zeros(w);
        }
    }
    if bag {
        ratio_of_bags(&a, &b)
    } else {
        ratio_of_words(&a, &b)
    }
}

fn env_num(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Runs `job` for each index of `0..n` on a few threads.
fn parallel(n: usize, job: &(dyn Fn(usize) + Sync)) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..WORKERS {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                if i >= n {
                    break;
                }
                job(i);
            });
        }
    });
}

/// The name Pandoc has for a type when it reads it.
fn pandoc_from(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "md" => "markdown",
        "html" => "html",
        "docx" => "docx",
        "odt" => "odt",
        "rtf" => "rtf",
        "epub" => "epub",
        "xlsx" => "xlsx",
        "csv" => "csv",
        _ => return None,
    })
}

/// The name Pandoc has for a type when it writes it. Of the sheets' types
/// Pandoc writes only HTML.
fn pandoc_to(target: &str) -> Option<&'static str> {
    Some(match target {
        // Pipe tables only: Pandoc's own reader loses the simple tables its
        // writer puts after a list.
        "md" => "markdown-simple_tables-multiline_tables-grid_tables",
        "html" => "html5",
        "docx" => "docx",
        "odt" => "odt",
        "rtf" => "rtf",
        "epub" => "epub3",
        "txt" => "plain",
        _ => return None,
    })
}

/// Kiln's own conversion and Pandoc's, for every pair.
fn convert_all(ctx: &Ctx, pairs: &mut [Pair]) {
    let done = Mutex::new(Vec::new());
    let first = AtomicUsize::new(0);
    {
        let pairs: &[Pair] = pairs;
        parallel(pairs.len(), &|i| {
            let p = &pairs[i];
            let src = &ctx.sources[p.src];
            let stem = format!("{}-{}", src.id, p.target);
            let mut notes = Vec::new();
            let native = match ctx.tools.kiln_convert(
                &src.path,
                p.target,
                &ctx.work.join("native").join(&stem),
            ) {
                Ok(mut files) => {
                    files.sort();
                    Some(files.remove(0))
                }
                Err(e) => {
                    notes.push(format!("Kiln: {e}"));
                    None
                }
            };
            let mut pandoc = None;
            let mut pandoc_err = false;
            let can_write = if is_sheet(&src.ext) {
                p.target == "html"
            } else {
                true
            };
            if let (Some(from), Some(to), true) =
                (pandoc_from(&src.ext), pandoc_to(p.target), can_write)
            {
                let out = ctx
                    .work
                    .join("pandoc")
                    .join(&stem)
                    .join(format!("{}.{}", src.id, p.target));
                match ctx.tools.pandoc_convert(&src.path, from, to, &out) {
                    Ok(()) => pandoc = Some(out),
                    Err(e) => {
                        pandoc_err = true;
                        notes.push(format!("Pandoc: {e}"));
                    }
                }
            }
            done.lock()
                .unwrap()
                .push((i, native, pandoc, pandoc_err, notes));
            let n = first.fetch_add(1, Ordering::SeqCst) + 1;
            if n % 25 == 0 {
                eprintln!("converted {n} of {}", pairs.len());
            }
        });
    }
    for (i, native, pandoc, pandoc_err, notes) in done.into_inner().unwrap() {
        pairs[i].native = native;
        pairs[i].pandoc = pandoc;
        pairs[i].pandoc_err = pandoc_err;
        pairs[i].notes.extend(notes);
    }
}

/// What to give LibreOffice's `--convert-to` for a target.
fn lo_target(sheet: bool, target: &str) -> String {
    match (sheet, target) {
        (false, "docx") => "docx:MS Word 2007 XML",
        (false, "txt") => "txt:Text (encoded):UTF8",
        (false, "pdf") => "pdf:writer_pdf_Export",
        (true, "xlsx") => "xlsx:Calc MS Excel 2007 XML",
        (true, "csv") => "csv:Text - txt - csv (StarCalc):44,34,76,1",
        (true, "html") => "html:HTML (StarCalc)",
        (true, "pdf") => "pdf:calc_pdf_Export",
        (_, other) => other,
    }
    .to_string()
}

/// LibreOffice's conversion of every pair, one run for each source type and
/// target, so it starts once for a whole batch.
fn libreoffice(ctx: &Ctx, pairs: &mut [Pair]) {
    if ctx.tools.soffice.is_none() {
        return;
    }
    // LibreOffice has no import filter for MOBI, and shows its bytes as text,
    // or for EPUB, which it refuses.
    let mut groups: Vec<(String, &'static str)> = pairs
        .iter()
        .map(|p| (ctx.sources[p.src].ext.clone(), p.target))
        .filter(|(ext, _)| !matches!(ext.as_str(), "mobi" | "epub"))
        // LibreOffice 26.8 never finishes writing text from the fixture DOCX,
        // whichever text filter it is given, and holds up the whole batch.
        .filter(|(ext, target)| !(ext == "docx" && *target == "txt"))
        .collect();
    groups.sort();
    groups.dedup();
    for (ext, target) in groups {
        let idx: Vec<usize> = (0..pairs.len())
            .filter(|&i| ctx.sources[pairs[i].src].ext == ext && pairs[i].target == target)
            .collect();
        let files: Vec<PathBuf> = idx
            .iter()
            .map(|&i| ctx.sources[pairs[i].src].lo_path.clone())
            .collect();
        let outdir = ctx.work.join("lo").join(format!("{ext}-{target}"));
        // HTML opens as a web page unless it is told to open as a document.
        let infilter = (ext == "html").then_some("HTML (StarWriter)");
        eprintln!("LibreOffice: {ext} to {target}, {} files", files.len());
        let to = lo_target(is_sheet(&ext), target);
        let mut result = ctx.tools.soffice_batch(&files, &to, infilter, &outdir);
        if result.as_ref().is_err_and(|e| e.contains("timed out")) {
            // LibreOffice now and then stalls; once more.
            result = ctx.tools.soffice_batch(&files, &to, infilter, &outdir);
        }
        for &i in &idx {
            let out = outdir.join(format!("{}.{}", ctx.sources[pairs[i].src].id, target));
            if out.is_file() && std::fs::metadata(&out).is_ok_and(|m| m.len() > 0) {
                pairs[i].lo = Some(out);
            } else {
                let why = result
                    .as_ref()
                    .err()
                    .cloned()
                    .unwrap_or_else(|| "wrote no file".to_string());
                pairs[i].lo_err = true;
                pairs[i].notes.push(format!("LibreOffice: {why}"));
            }
        }
    }
}

/// The cell text of every ODS file in the run, through LibreOffice's CSV.
fn ods_cell_text(ctx: &Ctx, pairs: &[Pair]) -> HashMap<PathBuf, String> {
    let mut files: Vec<PathBuf> = Vec::new();
    for p in pairs {
        if p.target == "ods" {
            files.extend(p.native.iter().chain(p.lo.iter()).cloned());
        }
    }
    let mut out = HashMap::new();
    if files.is_empty() || ctx.tools.soffice.is_none() {
        return out;
    }
    let input = ctx.work.join("ods-in");
    std::fs::create_dir_all(&input).expect("the work folder is writable");
    let copies: Vec<PathBuf> = (0..files.len())
        .map(|n| input.join(format!("{n}.ods")))
        .collect();
    for (f, c) in files.iter().zip(&copies) {
        let _ = std::fs::copy(f, c);
    }
    let dir = ctx.work.join("ods-csv");
    let _ = ctx
        .tools
        .soffice_batch(&copies, &lo_target(true, "csv"), None, &dir);
    for (f, n) in files.iter().zip(0..) {
        if let Ok(text) = std::fs::read(dir.join(format!("{n}.csv"))) {
            out.insert(f.clone(), String::from_utf8_lossy(&text).into_owned());
        }
    }
    out
}

/// The words of a file, read by a reader that is not Kiln's.
fn extract(ctx: &Ctx, path: &Path, ext: &str) -> Result<String, String> {
    match ext {
        "txt" | "csv" => std::fs::read(path)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .map_err(|e| e.to_string()),
        "pdf" => pdftext::extract(path),
        "ods" => ctx
            .ods_text
            .get(path)
            .cloned()
            .ok_or_else(|| "LibreOffice gave no cells".to_string()),
        other => {
            let from = pandoc_from(other).ok_or_else(|| format!("no reader for .{other}"))?;
            let text = ctx.tools.pandoc_text(path, from)?;
            Ok(if other == "xlsx" {
                compare::trim_float_zeros(&text)
            } else {
                text
            })
        }
    }
}

/// A source's own words, or `None` when no independent reader has them.
fn source_text(ctx: &Ctx, src: &Source) -> Option<String> {
    if ctx.tools.pandoc.is_none() && !matches!(src.ext.as_str(), "txt" | "csv") {
        return None;
    }
    extract(ctx, &src.path, &src.ext).ok()
}

/// Whether LibreOffice opens Kiln's DOCX, ODT, XLSX and ODS, and whether its
/// EPUB is well formed.
fn validate(ctx: &Ctx, pairs: &mut [Pair]) {
    for p in pairs.iter_mut().filter(|p| p.target == "epub") {
        if let Some(f) = &p.native {
            p.invalid = validity::check_epub(f)
                .err()
                .map(|e| format!("EPUB check: {e}"));
        }
    }
    if ctx.tools.soffice.is_none() {
        return;
    }
    for ext in ["docx", "odt", "xlsx", "ods"] {
        let idx: Vec<usize> = (0..pairs.len())
            .filter(|&i| pairs[i].target == ext && pairs[i].native.is_some())
            .collect();
        if idx.is_empty() {
            continue;
        }
        let input = ctx.work.join("valid").join(ext);
        std::fs::create_dir_all(&input).expect("the work folder is writable");
        let files: Vec<PathBuf> = idx
            .iter()
            .enumerate()
            .map(|(n, &i)| {
                let to = input.join(format!("{n}.{ext}"));
                let _ = std::fs::copy(pairs[i].native.as_ref().expect("filtered"), &to);
                to
            })
            .collect();
        eprintln!("LibreOffice opens Kiln's {ext}: {} files", files.len());
        let outdir = ctx.work.join("valid").join(format!("{ext}-pdf"));
        let _ = ctx.tools.soffice_batch(&files, "pdf", None, &outdir);
        for (n, &i) in idx.iter().enumerate() {
            let ok = std::fs::metadata(outdir.join(format!("{n}.pdf"))).is_ok_and(|m| m.len() > 0);
            if !ok {
                pairs[i].invalid = Some("LibreOffice could not open Kiln's file".to_string());
            }
        }
    }
}

/// Why a fixture of this type may have no reference, or `None` when it must.
fn no_reference_reason(ext: &str) -> Option<&'static str> {
    match ext {
        "mobi" => Some("Pandoc has no MOBI reader and LibreOffice has no MOBI import filter"),
        _ => None,
    }
}

/// Kiln reads its own output back, and the text of that against the text of
/// Kiln's reading of the source. A PDF is read by the PDF text reader.
fn self_check(ctx: &Ctx, src: usize, native: &Path, target: &str) -> Result<f64, String> {
    let source = &ctx.sources[src];
    let plain = |path: &Path, ext: &str| -> Result<String, String> {
        let doc = kiln_doc::read_document(path, ext, &|| false).map_err(|e| e.to_string())?;
        let bytes = kiln_doc::write::write(&doc, "txt").map_err(|e| e.to_string())?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    let own = plain(&source.path, &source.ext)?;
    let out = if target == "pdf" {
        pdftext::extract(native)?
    } else {
        plain(native, target)?
    };
    Ok(score(ctx, src, &own, &out, false, false))
}

fn analyse_all(ctx: &Ctx, pairs: &[Pair]) -> Vec<Row> {
    let rows: Mutex<Vec<Option<Row>>> = Mutex::new((0..pairs.len()).map(|_| None).collect());
    parallel(pairs.len(), &|i| {
        let row = analyse(ctx, &pairs[i]);
        rows.lock().unwrap()[i] = Some(row);
    });
    rows.into_inner().unwrap().into_iter().flatten().collect()
}

fn analyse(ctx: &Ctx, p: &Pair) -> Row {
    let src = &ctx.sources[p.src];
    let gated = src.origin == Origin::Fixture;
    let mut row = Row {
        origin: src.origin,
        src_id: src.id.clone(),
        src_ext: src.ext.clone(),
        target: p.target.to_string(),
        text_pandoc: None,
        text_lo: None,
        structure: None,
        pages: None,
        mad: None,
        contact_sheet: None,
        notes: p.notes.clone(),
        failures: Vec::new(),
        allowed: None,
        self_check: None,
    };
    let fail = |row: &mut Row, why: String| {
        row.notes.push(why.clone());
        if gated {
            row.failures.push(why);
        }
    };
    if let Some(why) = &p.invalid {
        fail(&mut row, why.clone());
    }
    let Some(native) = &p.native else {
        fail(&mut row, "Kiln wrote no file".to_string());
        return row;
    };

    // Text.
    let kiln_text = match extract(ctx, native, p.target) {
        Ok(t) => Some(t),
        Err(e) => {
            fail(&mut row, format!("could not read Kiln's output: {e}"));
            None
        }
    };
    if p.pandoc_err {
        fail(&mut row, "Pandoc did not make its reference".to_string());
    }
    if p.lo_err {
        fail(
            &mut row,
            "LibreOffice did not make its reference".to_string(),
        );
    }
    if let Some(k) = &kiln_text {
        let pandoc_text = match &p.pandoc {
            Some(f) => match extract(ctx, f, p.target) {
                Ok(t) => Some(t),
                Err(e) => {
                    fail(&mut row, format!("could not read Pandoc's output: {e}"));
                    None
                }
            },
            None => {
                let own = ctx.source_text[p.src].clone();
                let expected = ctx.tools.pandoc.is_some()
                    && (matches!(src.ext.as_str(), "txt" | "csv")
                        || pandoc_from(&src.ext).is_some());
                if own.is_none() && expected {
                    fail(&mut row, "could not read the source".to_string());
                }
                own
            }
        };
        let lo_text = match &p.lo {
            Some(f) => match extract(ctx, f, p.target) {
                Ok(t) => Some(match (p.target, is_sheet(&src.ext)) {
                    ("pdf", true) => compare::drop_page_footers(&t),
                    _ => t,
                }),
                Err(e) => {
                    fail(
                        &mut row,
                        format!("could not read LibreOffice's output: {e}"),
                    );
                    None
                }
            },
            None => None,
        };
        // LibreOffice's EPUB export writes every bullet list as a numbered
        // one, so the numbers that start a line are dropped from both sides.
        let kiln_vs_lo = if p.target == "epub" {
            compare::drop_list_numbers(k)
        } else {
            k.clone()
        };
        let lo_text = lo_text.map(|t| {
            if p.target == "epub" {
                compare::drop_list_numbers(&t)
            } else {
                t
            }
        });
        if std::env::var_os("KILN_HARNESS_KEEP").is_some() {
            let dir = ctx.work.join("text");
            let _ = std::fs::create_dir_all(&dir);
            let stem = format!("{}-{}", src.id, p.target);
            let _ = std::fs::write(dir.join(format!("{stem}.kiln.txt")), k);
            let _ = std::fs::write(
                dir.join(format!("{stem}.pandoc.txt")),
                pandoc_text.as_deref().unwrap_or(""),
            );
            let _ = std::fs::write(
                dir.join(format!("{stem}.lo.txt")),
                lo_text.as_deref().unwrap_or(""),
            );
        }
        // Pandoc's RTF reader sets a document's list items ahead of the rest
        // of its text, so against Pandoc the order of an RTF source's words
        // cannot be judged. Pandoc's XLSX reader shows 6 as 6.0, and its
        // conversion carries that into every format.
        let pandoc_text = pandoc_text.map(|t| {
            if src.ext == "xlsx" {
                compare::trim_float_zeros(&t)
            } else {
                t
            }
        });
        let bag = src.ext == "rtf";
        row.text_pandoc = pandoc_text.map(|t| score(ctx, p.src, k, &t, bag, false));
        row.text_lo = lo_text.map(|t| score(ctx, p.src, &kiln_vs_lo, &t, false, src.ext == "csv"));
        if let Some(s) = row.text_pandoc.filter(|s| *s < GATE_PANDOC) {
            fail(
                &mut row,
                format!("text against Pandoc {s:.3} is under {GATE_PANDOC}"),
            );
        }
        if let Some(s) = row.text_lo.filter(|s| *s < GATE_LIBREOFFICE) {
            fail(
                &mut row,
                format!("text against LibreOffice {s:.3} is under {GATE_LIBREOFFICE}"),
            );
        }
        // A fixture pair needs a reference, or a reason it has none and a
        // self-check in its place.
        if gated && row.text_pandoc.is_none() && row.text_lo.is_none() && !ctx.relaxed {
            match no_reference_reason(&src.ext) {
                Some(why) => {
                    row.allowed = Some(why.to_string());
                    match self_check(ctx, p.src, native, p.target) {
                        Ok(s) => {
                            row.self_check = Some(s);
                            if s < GATE_PANDOC {
                                fail(
                                    &mut row,
                                    format!("self-check {s:.3} is under {GATE_PANDOC}"),
                                );
                            }
                        }
                        Err(e) => fail(&mut row, format!("self-check: {e}")),
                    }
                }
                None => fail(&mut row, "no reference was made for this pair".to_string()),
            }
        }
    }

    // Structure: Pandoc's reading of Kiln's file against its reading of
    // Pandoc's own file.
    if let (Some(pf), Some(from), true) = (
        &p.pandoc,
        pandoc_from(p.target),
        source_holds_structure(&src.ext),
    ) {
        match (
            ctx.tools.pandoc_json(native, from),
            ctx.tools.pandoc_json(pf, from),
        ) {
            (Ok(k), Ok(r)) => {
                let mut diffs = differences(&src.ext, p.target, &count(&k), &count(&r));
                if is_sheet(&src.ext) {
                    diffs.retain(|(f, _, _)| matches!(f, Feature::TableRows | Feature::TableCells));
                }
                if !diffs.is_empty() {
                    let list: Vec<String> = diffs
                        .iter()
                        .map(|(f, a, b)| format!("{} {a} against {b}", f.name()))
                        .collect();
                    fail(
                        &mut row,
                        format!("structure differs from Pandoc's: {}", list.join(", ")),
                    );
                }
                row.structure = Some(diffs);
            }
            (a, b) => {
                for e in [a.err(), b.err()].into_iter().flatten() {
                    fail(&mut row, format!("structure: {e}"));
                }
            }
        }
    }

    // Pages.
    if p.target == "pdf" {
        if let Some(lo) = &p.lo {
            let stem = format!("{}-pdf", src.id);
            let kiln_dir = ctx.work.join("pages-kiln").join(&stem);
            let lo_dir = ctx.work.join("pages-lo").join(&stem);
            let sheet = ctx.report_dir.join(format!("contact-{}.png", src.id));
            let pages = visual::render(&ctx.tools, native, &kiln_dir)
                .and_then(|k| visual::render(&ctx.tools, lo, &lo_dir).map(|l| (k, l)));
            match pages.and_then(|(k, l)| visual::compare(&k, &l, Some(&sheet))) {
                Ok(v) => {
                    row.pages = Some((v.kiln_pages, v.other_pages));
                    row.mad = v.mad;
                    row.contact_sheet = Some(format!("contact-{}.png", src.id));
                }
                Err(e) => row.notes.push(format!("visual: {e}")),
            }
        }
    }
    row
}
