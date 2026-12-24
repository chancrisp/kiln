use super::*;
use kiln_core::workflow::WorkflowStep;
use std::io::Write;

thread_local! {
    static PROBE_WRITER: std::cell::RefCell<Option<(PathBuf, PathBuf, usize)>> = const { std::cell::RefCell::new(None) };
    static FAULTS: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(vec![]) };
}
/// Make this thread's next identity read of `path` fail.
fn fail_next_read(path: PathBuf) {
    FAULTS.with_borrow_mut(|f| f.push(path));
}
pub(super) fn injected_fault(path: &Path) -> Result<(), String> {
    PROBE_WRITER.with_borrow_mut(|probe| {
        if let Some((first, later, visits)) = probe {
            if first == path {
                *visits += 1;
                if *visits == 2 {
                    let err = fs::OpenOptions::new().append(true).open(later).unwrap_err();
                    assert_eq!(err.raw_os_error(), Some(32)); // ERROR_SHARING_VIOLATION
                    *probe = None;
                }
            }
        }
    });
    FAULTS.with_borrow_mut(|f| match f.iter().position(|p| p == path) {
        Some(i) => {
            f.remove(i);
            Err("injected metadata error".into())
        }
        None => Ok(()),
    })
}

const IMAGE: &[u8] = include_bytes!("../../../../../../tests/fixtures/photo.png");
fn job(d: &Path) -> Export {
    let dest = d.join("out");
    fs::create_dir(&dest).unwrap();
    let opts = Options {
        out_dir: Some(dest),
        ..Options::default()
    };
    let flow = Workflow::new(
        "Small JPG".into(),
        vec![WorkflowStep::convert("jpg", &opts)],
        true,
    );
    Export {
        kiln: Arc::new(Kiln::new()),
        book: Book::default(),
        flow,
        opts,
        tree: true,
        history: None,
        meter: Default::default(),
    }
}
#[test]
fn history_does_not_replace_an_existing_unreadable_record() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plan.toml");
    fs::write(&path, b"partial =").unwrap();
    assert!(write_new(&path, &std::collections::BTreeMap::from([("version", 1)])).is_err());
    assert_eq!(fs::read(path).unwrap(), b"partial =");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn edits_that_preserve_length_and_last_write_time_are_not_undoable() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("edited.jpg");
    fs::write(&path, b"original").unwrap();
    let saved = Stamp::read(&path).unwrap();
    let time = fs::metadata(&path).unwrap().modified().unwrap();
    std::thread::sleep(Duration::from_millis(30));
    let mut file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.write_all(b"modified").unwrap();
    file.set_modified(time).unwrap();
    drop(file);
    let edited = Stamp::read(&path).unwrap();
    assert_eq!(saved.id, edited.id);
    assert_eq!(saved.bytes, edited.bytes);
    assert_eq!(saved.modified, edited.modified);
    assert!(!saved.matches());
}

#[test]
fn history_never_adopts_a_replacement_between_save_and_batch_completion() {
    use crate::win::JobNews;
    use kiln_core::{JobEvent, JobId};
    let d = tempfile::tempdir().unwrap();
    let j = job(d.path());
    let input = d.path().join("photo.png");
    fs::write(&input, IMAGE).unwrap();
    let mut stamps = vec![];
    for i in 0..3 {
        let paths = j
            .flow
            .run(&j.kiln, &input, &j.opts, &mut |_| {}, &CancelToken::new())
            .unwrap();
        let news = JobNews::on_runner_thread(JobEvent::Finished(JobId(i), Ok(paths)));
        assert_eq!(news.stamps.len(), 1);
        let path = &news.stamps[0].path;
        if i == 0 {
            // Keep even size and timestamps identical. Only the ID differs.
            let old = d.path().join("original.jpg");
            fs::rename(path, &old).unwrap();
            fs::copy(&old, path).unwrap();
            assert_ne!(Stamp::read(path).unwrap().id, news.stamps[0].id);
        } else if i == 1 {
            fs::write(path, b"edited").unwrap();
        }
        stamps.extend(news.stamps);
    }
    let unchanged = stamps[2].path.clone();
    let finished = Finished {
        source: Stamp::read(&input).unwrap(),
        dest: d.path().join("out"),
        result: Ok(stamps),
    };
    j.book.remember(Arc::new(j.flow), vec![finished]);
    assert_eq!(j.book.list()[0].outputs(), [unchanged]);
}

#[test]
fn a_failed_second_save_reports_partial_progress_and_retries_only_the_remainder() {
    let d = tempfile::tempdir().unwrap();
    let mut j = job(d.path());
    let dest = j.opts.out_dir.as_ref().unwrap();
    // A separate scratch volume exercises the copy fallback in job::place.
    let staging =
        std::env::var_os("KILN_TEST_FIT_WORK").map(|root| tempfile::tempdir_in(root).unwrap());
    if let Some(work) = &staging {
        j.opts.temp_root = Some(work.path().to_owned());
        assert_ne!(work.path().components().next(), dest.components().next());
        eprintln!(
            "Placing from {} into {}",
            work.path().display(),
            dest.display()
        );
    }
    let inputs = ["first.jpg", "second.jpg"].map(|name| d.path().join(name));
    let jpg = include_bytes!("../../../../../../tests/fixtures/sample.jpg");
    for input in &inputs {
        fs::write(input, jpg).unwrap();
    }
    let blocked: Vec<_> = (0..kiln_core::output::MAX_NAME_ATTEMPTS)
        .map(|i| {
            dest.join(if i == 0 {
                "second.jpg".to_string()
            } else {
                format!("second ({i}).jpg")
            })
        })
        .collect();
    kiln_core::output::set_aside(&blocked);
    let result = j.book.fit(
        &j.kiln,
        &inputs,
        2 * jpg.len() as u64,
        &j.opts,
        &j.meter,
        &CancelToken::new(),
    );
    kiln_core::output::let_go(&blocked);
    let record = result.unwrap();
    let line = j.meter.line().unwrap();
    assert!(
        line.ends_with("1 of 2 saved   ·   second.jpg") && !line.starts_with("100%"),
        "{line}"
    );
    assert_eq!(j.book.list().len(), 1);
    assert_eq!(record.outputs(), [dest.join("first.jpg")]);
    assert_eq!(record.retry(), inputs[1..]);
    let mut too_small = record.clone();
    too_small.fit_limit = Some(jpg.len() as u64);
    assert!(j
        .book
        .finish_fit(&j.kiln, too_small, &j.opts, &j.meter, &CancelToken::new())
        .is_err());
    assert_eq!(fs::read_dir(dest).unwrap().count(), 1);
    let done = j
        .book
        .finish_fit(&j.kiln, record, &j.opts, &j.meter, &CancelToken::new())
        .unwrap();
    assert_eq!(j.book.list().len(), 1);
    assert!(done.retry().is_empty());
    assert_eq!(
        done.outputs(),
        [dest.join("first.jpg"), dest.join("second.jpg")]
    );
    assert_eq!(fs::read_dir(dest).unwrap().count(), 2);
    assert!(j.meter.line().unwrap().starts_with("100%"));
}

#[test]
fn save_a_tree_retry_only_failed_and_protect_changed_outputs() {
    let d = tempfile::tempdir().unwrap();
    let mut paths = vec![];
    for folder in ["day1", "day2", "day3"] {
        let dir = d.path().join(folder);
        fs::create_dir(&dir).unwrap();
        let p = dir.join("photo.png");
        fs::write(
            &p,
            if folder == "day3" {
                b"unreadable"
            } else {
                IMAGE
            },
        )
        .unwrap();
        paths.push(p);
    }
    let batch = job(d.path());
    let record = batch.run(&paths, &CancelToken::new()).unwrap();
    assert_eq!(
        batch.meter.line().as_deref(),
        Some("100%   ·   3 of 3 processed   ·   photo.png")
    );
    assert_eq!(record.retry(), paths[2..]);
    assert_eq!(record.outputs().len(), 2);
    assert!(record.outputs()[0].ends_with("day1/photo.jpg"));
    assert!(record.outputs()[1].ends_with("day2/photo.jpg"));
    fs::write(&paths[2], IMAGE).unwrap();
    assert!(record.retry().is_empty());
    let mut changed = fs::OpenOptions::new()
        .append(true)
        .open(&record.outputs()[0])
        .unwrap();
    changed.write_all(b"change").unwrap();
    assert_eq!(record.outputs().len(), 1);
    assert!(!d.path().join("history").exists());
}
#[test]
fn only_unfinished_jobs_resume_and_history_cannot_authorize_undo() {
    let d = tempfile::tempdir().unwrap();
    let mut j = job(d.path());
    let root = d.path().join("history");
    j.history = Some(root.clone());
    let input = d.path().join("photo.png");
    fs::write(&input, IMAGE).unwrap();
    let a = j
        .run(std::slice::from_ref(&input), &CancelToken::new())
        .unwrap();
    assert_eq!(a.outputs().len(), 1);
    let plan = Plan {
        flow: j.flow.clone(),
        sources: vec![Stamp::read(&input).unwrap()],
        dest: a.dir.clone(),
        tree: false,
    };
    let other = root.join("uncompleted");
    fs::create_dir(&other).unwrap();
    write_new(&other.join("plan.toml"), &plan).unwrap();
    let records = past(&root, &j.kiln, &CancelToken::new());
    assert_eq!(records.len(), 2);
    assert_eq!(
        records.iter().flat_map(Record::retry).collect::<Vec<_>>(),
        vec![input]
    );
    assert!(records.iter().all(|r| r.outputs().is_empty()));
    let interrupted = records.iter().find(|r| !r.retry().is_empty()).unwrap();
    let recovered = j.retry(interrupted, &CancelToken::new()).unwrap();
    assert_eq!(recovered.outputs().len(), 1);
    let reopened = past(&root, &j.kiln, &CancelToken::new());
    assert_eq!(reopened.len(), 2);
    assert!(reopened.iter().all(|r| r.retry().is_empty()));
    assert!(reopened.iter().all(|r| r.outputs().is_empty()));
    assert_eq!(std::fs::read_dir(&a.dir).unwrap().count(), 2);
}
#[test]
fn retries_keep_one_batch_and_the_original_subfolders_after_another_failure() {
    let d = tempfile::tempdir().unwrap();
    let j = job(d.path());
    let mut files = vec![];
    for day in ["day1", "day2"] {
        let dir = d.path().join(day);
        fs::create_dir(&dir).unwrap();
        let file = dir.join("photo.png");
        fs::write(&file, IMAGE).unwrap();
        files.push(file);
    }
    let out = j.opts.out_dir.as_ref().unwrap();
    // A file blocks creation of one of the requested subfolders.
    let blocked = out.join("day2");
    fs::write(&blocked, b"existing").unwrap();
    let cancel = CancelToken::new();
    let original = j.run(&files, &cancel).unwrap();
    assert_eq!(original.retry(), files[1..]);
    assert!(original.rows[1]
        .error
        .as_deref()
        .unwrap()
        .contains("A file blocks the folder"));
    assert!(j.meter.line().unwrap().contains("2 of 2 processed"));
    let failed_again = j.retry(&original, &cancel).unwrap();
    assert!(j.meter.line().unwrap().contains("1 of 1 processed"));
    assert_eq!(j.book.list().len(), 1);
    assert_eq!(failed_again.rows.len(), 2);
    assert_eq!(failed_again.retry(), files[1..]);
    fs::rename(&blocked, out.join("preserved")).unwrap();
    let success = j.retry(&failed_again, &cancel).unwrap();
    assert_eq!(
        success.outputs(),
        [out.join("day1/photo.jpg"), out.join("day2/photo.jpg")]
    );
    assert!(success.retry().is_empty());
    assert_eq!(j.book.list().len(), 1);
    assert!(j.book.list()[0].retry().is_empty());
    assert_eq!(fs::read_dir(out.join("day1")).unwrap().count(), 1);
    assert_eq!(fs::read(out.join("preserved")).unwrap(), b"existing");
}

#[test]
fn resuming_saved_history_never_shares_the_previous_sessions_results() {
    let d = tempfile::tempdir().unwrap();
    let mut j = job(d.path());
    let root = d.path().join("journal");
    j.history = Some(root.clone());
    let out = j.opts.out_dir.as_ref().unwrap();
    let input = d.path().join("photo.png");
    let pending = d.path().join("pending.png");
    fs::write(&input, IMAGE).unwrap();
    fs::write(&pending, IMAGE).unwrap();
    let dir = root.join("interrupted");
    fs::create_dir_all(&dir).unwrap();
    let plan = Plan {
        flow: j.flow.clone(),
        sources: stamps(&[input.clone(), pending]).unwrap(),
        dest: out.clone(),
        tree: true,
    };
    write_new(&dir.join("plan.toml"), &plan).unwrap();
    let cancel = CancelToken::new();
    let mut previous = j.clone();
    previous.history = None;
    previous.book = Book::default();
    let old = previous.run(&[input], &cancel).unwrap();
    write_new(&dir.join("0.toml"), &old.rows[0]).unwrap();
    let past_batch = past(&root, &j.kiln, &cancel).pop().unwrap();
    let recovered = j.retry(&past_batch, &cancel).unwrap();
    assert_eq!(recovered.rows.len(), 2);
    assert!(recovered.has_earlier_outputs() && !recovered.is_from_history());
    assert_eq!(recovered.outputs(), [out.join("pending.jpg")]);
    assert_eq!(recovered.journal.as_deref(), Some(dir.as_path()));
    assert_eq!(j.book.list().len(), 1);
    let next_launch = past(&root, &j.kiln, &cancel);
    assert_eq!(next_launch.len(), 1);
    assert!(next_launch[0].retry().is_empty());
    assert!(next_launch[0].outputs().is_empty());
}

#[test]
fn saved_recovery_paths_cannot_request_network_or_device_access() {
    assert!(local_path(Path::new(r"C:\Photos\image.jpg")));
    assert!(local_path(Path::new(r"\\?\C:\Photos\image.jpg")));
    for path in [
        r"\\host\share\input",
        r"\\?\UNC\host\share\input",
        r"\\.\pipe\file",
        r"C:\Docs\..\file",
        r"C:\Doc.txt:other",
        "relative",
    ] {
        assert!(!local_path(Path::new(path)), "{path}");
    }
}
#[test]
fn watches_ignore_existing_unstable_unrelated_and_already_converted_files() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(root.join("old.png"), IMAGE).unwrap();
    let look = || scan(root, "png").unwrap();
    let mut seen = Arrivals::new(look());
    assert!(seen.update(look()).is_empty());
    let next = root.join("new.PNG");
    fs::write(&next, b"part").unwrap();
    fs::write(root.join("other.jpg"), b"other").unwrap();
    assert!(seen.update(look()).is_empty());
    let mut f = fs::OpenOptions::new().append(true).open(&next).unwrap();
    f.write_all(b"two").unwrap();
    assert!(seen.update(look()).is_empty());
    assert!(seen.update(look()).is_empty());
    drop(f);
    let ready = seen.update(look());
    assert_eq!(ready, [Stamp::read(&next).unwrap()]);
    seen.accept(ready, &[]);
    assert!(seen.update(look()).is_empty());
}
#[test]
fn an_incomplete_scan_never_reclassifies_existing_files_as_arrivals() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("scan.png");
    fs::write(&path, IMAGE).unwrap();
    let look = || scan(d.path(), "png").unwrap();
    let missing = || HashMap::from([(path.clone(), None)]);
    for start in [look(), missing()] {
        let mut seen = Arrivals::new(start);
        for next in [missing(), look(), look()] {
            assert!(seen.update(next).is_empty());
        }
    }
    let mut seen = Arrivals::new(look());
    fs::write(&path, b"an edit, not a new file").unwrap();
    assert!(seen.update(look()).is_empty());
    assert!(seen.update(look()).is_empty());
    fs::rename(&path, d.path().join("archived")).unwrap();
    fs::write(&path, IMAGE).unwrap();
    for next in [look(), missing(), look()] {
        assert!(seen.update(next).is_empty());
    }
    let ready = seen.update(look());
    assert_eq!(ready, [Stamp::read(&path).unwrap()]);
    seen.accept(ready, &[]);
    assert!(seen.update(look()).is_empty());
}

#[test]
fn a_stopped_rule_does_not_block_starting_again() {
    let d = tempfile::tempdir().unwrap();
    let j = job(d.path());
    let dir = d.path().join("incoming");
    fs::create_dir(&dir).unwrap();
    let w = Watch::start(dir.clone(), "png".into(), j.clone(), &[], |_| {}).unwrap();
    let moved = d.path().join("unavailable");
    fs::rename(&dir, &moved).unwrap();
    let worker = w.thread.as_ref().unwrap();
    worker.thread().unpark();
    for _ in 0..100 {
        if worker.is_finished() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(worker.is_finished());
    fs::rename(&moved, &dir).unwrap();
    let new_rule = Watch::start(dir, "png".into(), j, std::slice::from_ref(&w), |_| {});
    let mut current = vec![w, new_rule.expect("a stopped rule still owns the folder")];
    let message = Watch::refresh(&mut current, false).unwrap();
    assert!(
        message.starts_with("1 active rule. Stopped watching"),
        "{message}"
    );
    assert!(message.contains("Check the input folder"));
    assert_eq!(current.len(), 1);
    assert!(Watch::refresh(&mut current, false).is_none());
    assert!(Watch::refresh(&mut current, true)
        .unwrap()
        .contains("Watching "));
}

#[test]
fn a_real_watcher_writes_a_copy_and_stops() {
    let d = tempfile::tempdir().unwrap();
    let j = job(d.path());
    let dir = d.path().join("in");
    fs::create_dir(&dir).unwrap();
    let out = j.opts.out_dir.as_ref().unwrap().clone();
    assert!(Watch::start(out.clone(), "png".into(), j.clone(), &[], |_| {}).is_err());
    let w = Watch::start(dir.clone(), "png".into(), j.clone(), &[], |_| {}).unwrap();
    let mut reverse = j.clone();
    reverse.opts.out_dir = Some(dir.clone());
    assert!(Watch::start(
        out.clone(),
        "jpg".into(),
        reverse,
        std::slice::from_ref(&w),
        |_| {}
    )
    .is_err());
    assert!(Watch::start(
        dir.clone(),
        "PNG".into(),
        j.clone(),
        std::slice::from_ref(&w),
        |_| {}
    )
    .is_err());
    let input = dir.join("test.png");
    fs::write(&input, IMAGE).unwrap();
    for _ in 0..24 {
        if !j.book.list().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    assert_eq!(j.book.list().len(), 1);
    // Publish the replacement in a single rename between polls.
    let replacement = dir.join("new.tmp");
    fs::write(&replacement, IMAGE).unwrap();
    fs::rename(&replacement, &input).unwrap();
    for _ in 0..30 {
        if j.book.list().len() > 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    let status = w.status.lock().unwrap().clone();
    drop(w);
    assert_eq!(j.book.list().len(), 2, "{status}");
    assert_eq!(fs::read_dir(&out).unwrap().count(), 2);
    assert!(out.join("test.jpg").is_file());
    assert_eq!(fs::read(&input).unwrap(), IMAGE);
}

/// Scans of `dir` until its new files settle.
fn settle(seen: &mut Arrivals, dir: &Path) -> Vec<Stamp> {
    assert!(seen.update(scan(dir, "png").unwrap()).is_empty());
    seen.update(scan(dir, "png").unwrap())
}

#[test]
fn an_arrival_that_goes_while_queued_does_not_strand_the_others() {
    let d = tempfile::tempdir().unwrap();
    let j = job(d.path());
    let out = d.path().join("out");
    let dir = d.path().join("in");
    fs::create_dir(&dir).unwrap();
    let mut seen = Arrivals::new(scan(&dir, "png").unwrap());
    for name in ["move.png", "stay.png"] {
        fs::write(dir.join(name), IMAGE).unwrap();
    }
    let ready = settle(&mut seen, &dir);
    assert_eq!(ready.len(), 2);
    // The queue was held until here.
    fs::rename(dir.join("move.png"), d.path().join("moved.png")).unwrap();
    let mut refused = vec![];
    let cancel = CancelToken::new();
    let record = j.take(ready.clone(), &mut refused, &cancel).unwrap();
    assert_eq!(refused, [dir.join("move.png")]);
    assert_eq!(record.unwrap().outputs(), [out.join("stay.jpg")]);
    seen.accept(ready, &refused);
    // It comes back beside a later file. Both are new, the survivor isn't.
    fs::rename(d.path().join("moved.png"), dir.join("move.png")).unwrap();
    fs::write(dir.join("later.png"), IMAGE).unwrap();
    let ready = settle(&mut seen, &dir);
    assert_eq!(ready.len(), 2);
    refused.clear();
    let record = j.take(ready, &mut refused, &cancel).unwrap().unwrap();
    assert!(refused.is_empty());
    assert_eq!(record.outputs().len(), 2);
    assert_eq!(fs::read_dir(out).unwrap().count(), 3);
    // With every file gone there is nothing to record, and no error.
    let gone = vec![Stamp::unverified(&dir.join("gone.png"), 1)];
    assert!(j.take(gone, &mut refused, &cancel).unwrap().is_none());
    assert_eq!(j.book.list().len(), 2);
}

#[test]
fn an_arrival_replaced_while_queued_waits_for_its_writer_and_settles_again() {
    let d = tempfile::tempdir().unwrap();
    let j = job(d.path());
    let out = d.path().join("out");
    let dir = d.path().join("in");
    fs::create_dir(&dir).unwrap();
    let input = dir.join("email.png");
    let mut seen = Arrivals::new(scan(&dir, "png").unwrap());
    fs::write(&input, IMAGE).unwrap();
    let ready = settle(&mut seen, &dir);
    fs::rename(&input, d.path().join("aside.png")).unwrap();
    let mut writer = fs::File::create(&input).unwrap();
    writer.write_all(&IMAGE[..201]).unwrap();
    let cancel = CancelToken::new();
    let mut refused = vec![];
    assert!(j
        .take(ready.clone(), &mut refused, &cancel)
        .unwrap()
        .is_none());
    seen.accept(ready, &refused);
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    // Unchanged is not enough while the writer still has it open.
    for _ in 0..3 {
        assert!(seen.update(scan(&dir, "png").unwrap()).is_empty());
    }
    writer.write_all(&IMAGE[201..]).unwrap();
    drop(writer);
    let ready = settle(&mut seen, &dir);
    assert_eq!(ready.len(), 1);
    // The same file, reopened by a writer just before its turn.
    let writer = fs::OpenOptions::new().append(true).open(&input).unwrap();
    refused.clear();
    assert!(j
        .take(ready.clone(), &mut refused, &cancel)
        .unwrap()
        .is_none());
    seen.accept(ready, &refused);
    drop(writer);
    let ready = settle(&mut seen, &dir);
    refused.clear();
    let record = j.take(ready, &mut refused, &cancel).unwrap().unwrap();
    assert_eq!(record.outputs(), [out.join("email.jpg")]);
}

#[test]
fn a_writer_cannot_reopen_a_later_arrival_after_the_plan_is_written() {
    let d = tempfile::tempdir().unwrap();
    let mut j = job(d.path());
    let root = d.path().join("history");
    j.history = Some(root.clone());
    let paths = ["first.png", "later.png"].map(|name| d.path().join(name));
    for p in &paths {
        fs::write(p, IMAGE).unwrap();
    }
    let ready = stamps(&paths).unwrap();
    // Probe the second file when the first input is checked for conversion.
    // The history plan already includes both. No second batch can adopt it.
    PROBE_WRITER.with_borrow_mut(|slot| *slot = Some((paths[0].clone(), paths[1].clone(), 0)));
    let mut refused = vec![];
    let cancel = CancelToken::new();
    let record = j.take(ready, &mut refused, &cancel).unwrap().unwrap();
    assert!(PROBE_WRITER.with_borrow(Option::is_none));
    assert!(refused.is_empty());
    assert_eq!(record.outputs().len(), 2);
    assert!(record.retry().is_empty());
    assert!(past(&root, &j.kiln, &cancel)[0].retry().is_empty());
    assert!(fs::OpenOptions::new().append(true).open(&paths[1]).is_ok());
}

#[test]
fn waiting_exports_and_rules_stop_without_the_queue() {
    let d = tempfile::tempdir().unwrap();
    let j = job(d.path());
    let dir = d.path().join("in");
    fs::create_dir(&dir).unwrap();
    let busy = j.book.gate.lock().unwrap();
    let mut w = Watch::start(dir.clone(), "png".into(), j.clone(), &[], |_| {
        panic!("a paused rule isn't a failure")
    })
    .unwrap();
    fs::write(dir.join("photo.png"), IMAGE).unwrap();
    // A queued rule participates in quit confirmation even before its
    // first progress event. An idle watcher must not prompt on every quit.
    assert!(!w.busy());
    for _ in 0..30 {
        if w.busy() {
            break;
        }
        w.thread.as_ref().unwrap().thread().unpark();
        std::thread::sleep(Duration::from_millis(150));
    }
    assert!(w.busy());
    let worker = w.end().unwrap();
    let cancel = CancelToken::new();
    let export = {
        let (j, cancel, input) = (j.clone(), cancel.clone(), dir.join("photo.png"));
        std::thread::spawn(move || j.run(&[input], &cancel))
    };
    std::thread::sleep(Duration::from_millis(100));
    cancel.cancel();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while !(worker.is_finished() && export.is_finished()) {
        assert!(std::time::Instant::now() < until, "still waiting");
        std::thread::sleep(Duration::from_millis(10));
    }
    worker.join().unwrap();
    assert_eq!(export.join().unwrap().unwrap_err(), "Cancelled.");
    drop(busy);
    assert!(j.book.list().is_empty());
    assert_eq!(fs::read_dir(d.path().join("out")).unwrap().count(), 0);
}

#[test]
fn a_cancelled_batch_only_journals_the_files_it_finished() {
    let d = tempfile::tempdir().unwrap();
    let mut j = job(d.path());
    let root = d.path().join("history");
    j.history = Some(root.clone());
    let paths: Vec<_> = (0..40)
        .map(|i| {
            let path = d.path().join(format!("{i}.png"));
            fs::write(&path, IMAGE).unwrap();
            path
        })
        .collect();
    let cancel = CancelToken::new();
    let run = {
        let (j, paths, cancel) = (j.clone(), paths.clone(), cancel.clone());
        std::thread::spawn(move || j.run(&paths, &cancel))
    };
    let out = d.path().join("out");
    while !run.is_finished() && fs::read_dir(&out).unwrap().count() < 2 {
        std::thread::sleep(Duration::from_millis(1));
    }
    cancel.cancel();
    let record = run.join().unwrap().unwrap();
    let journal = record.journal.as_ref().unwrap();
    for (i, row) in record.rows.iter().enumerate() {
        let written = journal.join(format!("{i}.toml")).exists();
        assert_eq!(written, row.error.is_none(), "{i}");
    }
    let reopened = past(&root, &j.kiln, &CancelToken::new()).pop().unwrap();
    assert_eq!(reopened.retry(), record.retry());
}

#[test]
fn a_saved_file_that_cannot_be_identified_is_never_converted_again() {
    let d = tempfile::tempdir().unwrap();
    let mut j = job(d.path());
    let root = d.path().join("history");
    j.history = Some(root.clone());
    let input = d.path().join("stamp.png");
    fs::write(&input, IMAGE).unwrap();
    let saved = d.path().join("out/stamp.jpg");
    fail_next_read(d.path().join("out").join("stamp.jpg"));
    let cancel = CancelToken::new();
    let record = j.run(&[input], &cancel).unwrap();
    assert!(saved.is_file());
    assert!(FAULTS.with_borrow(Vec::is_empty), "the fault was used");
    assert_eq!(record.rows[0].outputs[0].path, saved);
    assert!(record.rows[0].outputs[0].bytes > 0);
    assert!(record.has_unverified());
    // Neither retried nor trusted, now or after a restart.
    let reopened = past(&root, &j.kiln, &cancel).pop().unwrap();
    for r in [&record, &reopened] {
        assert!(r.retry().is_empty());
        assert!(r.outputs().is_empty());
        assert!(j.retry(r, &cancel).is_err());
    }
    assert_eq!(fs::read_dir(d.path().join("out")).unwrap().count(), 1);
}

/// A PDF of two blank pages.
fn two_pages() -> Vec<u8> {
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>",
        "<</Type/Pages/Count 2/Kids[3 0 R 4 0 R]>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 72 72]/Resources<<>>>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 72 72]/Resources<<>>>>",
    ];
    let mut pdf = "%PDF-1.4\n".to_owned();
    let mut table = "xref\n0 5\n0000000000 65535 f \n".to_owned();
    for (i, object) in objects.iter().enumerate() {
        table += &format!("{:010} 00000 n \n", pdf.len());
        pdf += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
    }
    let start = pdf.len();
    pdf += &format!("{table}trailer\n<</Size 5/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n");
    pdf.into_bytes()
}

#[test]
fn split_results_keep_the_pages_that_were_identified() {
    let d = tempfile::tempdir().unwrap();
    let mut j = job(d.path());
    let root = d.path().join("history");
    j.history = Some(root.clone());
    j.flow = Workflow::new(
        "Pages".into(),
        vec![WorkflowStep::tool(kiln_core::Tool::SaveEachPage, &j.opts)],
        false,
    );
    let input = d.path().join("plan.pdf");
    fs::write(&input, two_pages()).unwrap();
    let cancel = CancelToken::new();
    let first = j.run(std::slice::from_ref(&input), &cancel).unwrap();
    let pages = first.outputs();
    assert_eq!(pages.len(), 2, "{:?}", first.rows[0].error);
    // The same names are free again in a second, empty folder.
    let again = d.path().join("again");
    fs::create_dir(&again).unwrap();
    j.opts.out_dir = Some(again.clone());
    let names: Vec<_> = pages
        .iter()
        .map(|p| again.join(p.file_name().unwrap()))
        .collect();
    fail_next_read(names[1].clone());
    let record = j.run(&[input], &cancel).unwrap();
    let paths: Vec<_> = record.rows[0].outputs.iter().map(|s| &s.path).collect();
    assert_eq!(paths, names.iter().collect::<Vec<_>>());
    assert_eq!(record.outputs(), names[..1]);
    assert!(record.retry().is_empty() && record.has_unverified());
    for reopened in past(&root, &j.kiln, &cancel) {
        assert_eq!(reopened.rows[0].outputs.len(), 2);
        assert!(reopened.retry().is_empty());
    }
}
