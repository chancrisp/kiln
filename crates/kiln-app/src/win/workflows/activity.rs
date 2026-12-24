//! Workflow exports share a sequential queue with folder rules. History is
//! per session unless the user explicitly asks to journal a batch.
use kiln_core::{workflow::Workflow, CancelToken, Kiln, Options};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, TryLockError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::win) struct Stamp {
    pub path: PathBuf,
    pub bytes: u64,
    modified: u64,
    created: u64,
    #[serde(default)]
    changed: i64,
    // A file index can exceed TOML's signed integer range. Older journals
    // have no ID and remain readable, but cannot authorize an action.
    #[serde(default)]
    id: Option<String>,
}
fn nanos(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64
}
fn ordinary(m: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // No reparse points, offline files or cloud recall on a watched folder.
    m.file_attributes() & (0x400 | 0x1000 | 0x40000 | 0x400000) == 0
}
impl Stamp {
    // Keep the result visible if Windows could only provide the length.
    // Lacking an ID it can never be used for sharing, retry or Undo.
    pub fn unverified(path: &Path, bytes: u64) -> Self {
        Self {
            path: path.into(),
            bytes,
            modified: 0,
            created: 0,
            changed: 0,
            id: None,
        }
    }
    /// The identity of a file Kiln has just placed. It exists whatever this
    /// read says, so a failure keeps it on record without authorizing
    /// anything.
    pub fn placed(path: &Path) -> Self {
        Self::read(path)
            .unwrap_or_else(|_| Self::unverified(path, fs::metadata(path).map_or(0, |m| m.len())))
    }
    pub fn verified(&self) -> bool {
        self.id.is_some()
    }
    pub fn read(path: &Path) -> Result<Self, String> {
        use std::os::windows::fs::OpenOptionsExt;
        #[cfg(test)]
        tests::injected_fault(path)?;
        // Read identity and metadata from one handle. Don't follow a link
        // or recall an offline file just to inspect a history entry.
        let file = fs::OpenOptions::new()
            .access_mode(0x80) // FILE_READ_ATTRIBUTES
            .custom_flags(0x0020_0000 | 0x0010_0000) // OPEN_REPARSE_POINT | OPEN_NO_RECALL
            .open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let m = file.metadata().map_err(|e| e.to_string())?;
        if !m.is_file() || !ordinary(&m) {
            return Err("Choose local files without links.".into());
        }
        let (volume, index, changed) =
            kiln_core::held::file_revision(&file).map_err(|e| e.to_string())?;
        Ok(Self {
            changed,
            id: Some(format!("{volume:08x}{index:016x}")),
            path: path.into(),
            bytes: m.len(),
            modified: nanos(m.modified().map_err(|e| e.to_string())?),
            created: nanos(m.created().map_err(|e| e.to_string())?),
        })
    }
    pub fn matches(&self) -> bool {
        self.id.is_some() && Self::read(&self.path).is_ok_and(|s| s == *self)
    }
}
const CHANGED: &str = "The input changed. Choose it again.";

/// Hold `stamp`'s file open against writers, renames and removal, if it is
/// still the same file and nothing is writing it.
fn settled(stamp: &Stamp) -> Option<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(1) // FILE_SHARE_READ
        .custom_flags(0x0020_0000 | 0x0010_0000)
        .open(&stamp.path)
        .ok()?;
    stamp.matches().then_some(file)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Plan {
    flow: Workflow,
    sources: Vec<Stamp>,
    dest: PathBuf,
    tree: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Entry {
    pub source: Stamp,
    pub outputs: Vec<Stamp>,
    pub error: Option<String>,
    // A successful retry cannot authorize sharing or undo of other files
    // loaded from disk. Only this process may mark a row live.
    #[serde(skip)]
    live: bool,
    // An ordinary Run saves beside each input. Never journaled: a saved
    // batch has one destination.
    #[serde(skip)]
    dest: Option<PathBuf>,
}

impl Entry {
    pub fn live(&self) -> bool {
        self.live
    }
}

/// How one file of an ordinary Run ended, as its own job reported it.
pub(super) struct Finished {
    pub source: Stamp,
    pub dest: PathBuf,
    pub result: Result<Vec<Stamp>, String>,
}
#[derive(Clone, Debug)]
pub(super) struct Record {
    pub name: String,
    pub rows: Vec<Entry>,
    pub dir: PathBuf,
    pub flow: Option<Workflow>,
    pub fit_limit: Option<u64>,
    pub tree: bool,
    pub journal: Option<PathBuf>,
    identity: Arc<()>,
}
impl Record {
    pub fn retry(&self) -> Vec<PathBuf> {
        self.rows
            .iter()
            .filter(|row| row.error.is_some() && row.source.matches())
            .map(|r| r.source.path.clone())
            .collect()
    }
    /// Every folder this batch saves to, or only those a retry would use.
    pub fn folders(&self, retry: bool) -> Vec<&Path> {
        let mut dirs: Vec<&Path> = vec![];
        let mut seen = std::collections::HashSet::new();
        for row in &self.rows {
            if retry && (row.error.is_none() || !row.source.matches()) {
                continue;
            }
            let dir = row.dest.as_deref().unwrap_or(&self.dir);
            if seen.insert(dir) {
                dirs.push(dir);
            }
        }
        dirs
    }
    /// Results from this session that Kiln saved but couldn't identify.
    pub fn has_unverified(&self) -> bool {
        self.rows
            .iter()
            .any(|row| row.live && row.outputs.iter().any(|s| !s.verified()))
    }
    pub fn is_from_history(&self) -> bool {
        self.rows.iter().all(|row| !row.live)
    }
    pub fn has_earlier_outputs(&self) -> bool {
        self.rows
            .iter()
            .any(|row| !row.live && !row.outputs.is_empty())
    }
    pub fn outputs(&self) -> Vec<PathBuf> {
        self.rows
            .iter()
            .filter(|r| r.live)
            .flat_map(|r| &r.outputs)
            .filter(|s| s.matches())
            .map(|s| s.path.clone())
            .collect()
    }
    pub fn label(&self) -> String {
        let ok = self.rows.iter().filter(|r| r.error.is_none()).count();
        let before = self
            .rows
            .iter()
            .map(|r| r.source.bytes)
            .fold(0u64, u64::saturating_add);
        let after = self
            .rows
            .iter()
            .flat_map(|r| &r.outputs)
            .map(|s| s.bytes)
            .fold(0u64, u64::saturating_add);
        format!(
            "{} · {ok}/{} · {} → {}",
            self.name,
            self.rows.len(),
            kiln_core::about(before),
            kiln_core::about(after)
        )
    }
}
#[derive(Clone, Default)]
pub(super) struct Book {
    rows: Arc<Mutex<Vec<Record>>>,
    gate: Arc<Mutex<()>>,
}
impl Book {
    pub fn list(&self) -> Vec<Record> {
        self.rows
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .rev()
            .cloned()
            .collect()
    }
    /// Wait for the shared export queue. Cancelling ends the wait.
    fn permit(&self, cancel: &CancelToken) -> Result<MutexGuard<'_, ()>, String> {
        loop {
            if cancel.is_cancelled() {
                return Err("Cancelled.".into());
            }
            match self.gate.try_lock() {
                Ok(permit) => return Ok(permit),
                Err(TryLockError::Poisoned(_)) => {
                    return Err("Restart Kiln to save again.".into());
                }
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }
    /// Both identities were captured by workers. Reopening either file
    /// here would authorize edits made during later jobs.
    pub fn remember(&self, flow: Arc<Workflow>, finished: Vec<Finished>) {
        if finished.is_empty() {
            return;
        }
        let rows: Vec<_> = finished
            .into_iter()
            .map(|f| {
                let (outputs, error) = match f.result {
                    Ok(outputs) => (outputs, None),
                    Err(e) => (vec![], Some(e)),
                };
                Entry {
                    source: f.source,
                    outputs,
                    error,
                    live: true,
                    dest: Some(f.dest),
                }
            })
            .collect();
        let dir = rows[0].dest.clone().unwrap_or_default();
        self.add(Record {
            name: flow.name.clone(),
            rows,
            dir,
            flow: Some((*flow).clone()),
            fit_limit: None,
            tree: false,
            journal: None,
            identity: Arc::new(()),
        });
    }
    fn add(&self, r: Record) {
        let mut book = self.rows.lock().unwrap_or_else(|p| p.into_inner());
        // Keep the latest attempt at this batch with its original successes.
        book.retain(|b| !Arc::ptr_eq(&b.identity, &r.identity));
        if book.len() >= 100 {
            book.remove(0);
        }
        book.push(r);
    }
    pub fn fit(
        &self,
        kiln: &Kiln,
        paths: &[PathBuf],
        max: u64,
        opts: &Options,
        meter: &super::meter::Meter,
        cancel: &CancelToken,
    ) -> Result<Record, String> {
        let record = Record {
            name: format!("Fit under {}", kiln_core::about(max)),
            rows: stamps(paths)?
                .into_iter()
                .map(|source| Entry {
                    source,
                    outputs: vec![],
                    live: true,
                    dest: None,
                    error: Some("Not saved".into()),
                })
                .collect(),
            dir: opts.out_dir.clone().ok_or("Choose an output folder.")?,
            tree: false,
            flow: None,
            fit_limit: Some(max),
            journal: None,
            identity: Arc::new(()),
        };
        self.finish_fit(kiln, record, opts, meter, cancel)
    }

    pub fn finish_fit(
        &self,
        kiln: &Kiln,
        mut record: Record,
        opts: &Options,
        meter: &super::meter::Meter,
        cancel: &CancelToken,
    ) -> Result<Record, String> {
        let _permit = self.permit(cancel)?;
        let mut remaining = record.fit_limit.ok_or("Choose a size limit.")?;
        let mut indices = Vec::new();
        let mut paths = Vec::new();
        for (i, row) in record.rows.iter().enumerate() {
            if row.error.is_none() {
                let [out] = row.outputs.as_slice() else {
                    return Err("Check the saved files before trying again.".into());
                };
                if !out.matches() {
                    return Err(
                        "A saved file changed. Check the results before starting again.".into(),
                    );
                }
                remaining = remaining
                    .checked_sub(out.bytes)
                    .ok_or("Check the total size.")?;
            } else if row.source.matches() {
                indices.push(i);
                paths.push(row.source.path.clone());
            }
        }
        if paths.is_empty() {
            return Err("No unchanged files to process.".into());
        }
        let mut opts = opts.clone();
        opts.out_dir = Some(record.dir.clone());
        let mut delivered = 0;
        let result = kiln_core::batch::fit_reporting(
            kiln,
            &paths,
            remaining,
            &opts,
            &mut |event| {
                if let Some(path) = event.output {
                    let row = &mut record.rows[indices[delivered]];
                    // Placement succeeded even if the file was immediately
                    // moved or locked. Never retry it or trust a later read.
                    row.outputs = vec![Stamp::placed(path)];
                    row.error = None;
                    delivered += 1;
                }
                meter.fit(event.input, event.saved, paths.len(), event.fraction);
            },
            cancel,
        );
        if let Err(e) = result {
            if delivered == 0 {
                return Err(e.to_string());
            }
            for &i in &indices[delivered..] {
                record.rows[i].error = Some(if cancel.is_cancelled() {
                    "Cancelled".into()
                } else if i == indices[delivered] {
                    e.to_string()
                } else {
                    "Not saved".into()
                });
            }
        }
        self.add(record.clone());
        Ok(record)
    }
}
fn stamps(paths: &[PathBuf]) -> Result<Vec<Stamp>, String> {
    paths.iter().map(|p| Stamp::read(p)).collect()
}

fn write_new(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let text = toml::to_string(value).map_err(|e| e.to_string())?;
    if text.len() > 4_194_304 {
        return Err("Too many files to save in one history entry.".into());
    }
    kiln_core::workflow::save_new_record(path, &text).map_err(|e| e.to_string())
}
fn read<T: serde::de::DeserializeOwned>(p: &Path) -> Option<T> {
    let m = p.symlink_metadata().ok()?;
    if !ordinary(&m) || !m.is_file() || m.len() > 4_194_304 {
        return None;
    }
    let mut text = String::new();
    fs::File::open(p)
        .ok()?
        .take(4_194_305)
        .read_to_string(&mut text)
        .ok()?;
    toml::from_str(&text).ok()
}
pub(super) fn history_dir() -> Option<PathBuf> {
    local_dir().map(|p| p.join("workflow-history"))
}
pub(super) fn local_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("Kiln"))
}
pub(super) fn local_path(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let mut components = path.components();
    matches!(components.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        && components.next() == Some(Component::RootDir)
        && components
            .all(|c| matches!(c, Component::Normal(name) if !name.to_string_lossy().contains(':')))
}

pub(super) fn past(root: &Path, kiln: &Kiln, cancel: &CancelToken) -> Vec<Record> {
    let Ok(items) = fs::read_dir(root) else {
        return vec![];
    };
    let mut dirs: Vec<_> = items
        .flatten()
        .filter(|d| d.file_type().is_ok_and(|m| m.is_dir()))
        .map(|d| d.path())
        .collect();
    dirs.sort();
    dirs.into_iter()
        .rev()
        .take(50)
        .take_while(|_| !cancel.is_cancelled())
        .filter_map(|dir| {
            let plan: Plan = read(&dir.join("plan.toml"))?;
            if plan.flow.validate(kiln).is_err()
                || !local_path(&plan.dest)
                || plan.sources.is_empty()
                || !plan.sources.iter().all(|s| local_path(&s.path))
            {
                return None;
            }
            let rows = plan
                .sources
                .into_iter()
                .enumerate()
                .take_while(|_| !cancel.is_cancelled())
                .map(|(i, source)| {
                    read::<Entry>(&dir.join(format!("recovered-{i}.toml")))
                        .filter(|r| {
                            r.source == source && r.error.is_none() && !r.outputs.is_empty()
                        })
                        .or_else(|| {
                            read::<Entry>(&dir.join(format!("{i}.toml")))
                                .filter(|r| r.source == source)
                        })
                        .unwrap_or(Entry {
                            source,
                            outputs: vec![],
                            error: Some("Interrupted".into()),
                            live: false,
                            dest: None,
                        })
                })
                .collect();
            Some(Record {
                name: plan.flow.name.clone(),
                rows,
                dir: plan.dest,
                flow: Some(plan.flow),
                fit_limit: None,
                tree: plan.tree,
                journal: Some(dir),
                identity: Arc::new(()),
            })
        })
        .collect()
}

/// Each existing ancestor is checked before descending. Never follow a
/// junction in the output tree to an unrelated destination.
fn folder(base: &Path, relative: &Path) -> Result<PathBuf, String> {
    let mut dir = base.to_owned();
    for component in relative.components() {
        let std::path::Component::Normal(part) = component else {
            return Err("Choose a valid subfolder.".into());
        };
        dir.push(part);
        if !dir.try_exists().map_err(|e| e.to_string())? {
            fs::create_dir(&dir).map_err(|e| e.to_string())?;
        }
        let m = dir.symlink_metadata().map_err(|e| e.to_string())?;
        if m.is_file() {
            return Err(format!(
                "A file blocks the folder {}. Rename it and retry.",
                dir.display()
            ));
        }
        if !m.is_dir() || !ordinary(&m) {
            return Err("A subfolder is a link or isn't local.".into());
        }
    }
    Ok(dir)
}
fn common(paths: &[PathBuf]) -> Option<PathBuf> {
    let mut root = paths.first()?.parent()?.to_path_buf();
    while !paths.iter().all(|p| p.starts_with(&root)) {
        if !root.pop() {
            return None;
        }
    }
    Some(root)
}

#[derive(Clone)]
pub(super) struct Export {
    pub kiln: Arc<Kiln>,
    pub book: Book,
    pub flow: Workflow,
    pub opts: Options,
    pub tree: bool,
    pub history: Option<PathBuf>,
    pub meter: super::meter::Meter,
}
impl Export {
    pub fn run(&self, paths: &[PathBuf], cancel: &CancelToken) -> Result<Record, String> {
        // Identify the files before waiting for other exports.
        let sources = stamps(paths)?;
        let _permit = self.book.permit(cancel)?;
        self.process(sources, None, None, cancel)
    }
    pub fn retry(&self, record: &Record, cancel: &CancelToken) -> Result<Record, String> {
        let _permit = self.book.permit(cancel)?;
        let sources = record.rows.iter().map(|row| row.source.clone()).collect();
        self.process(sources, Some(record), None, cancel)
    }
    /// Convert a folder rule's arrivals, as identified when they settled.
    /// Any that changed, went or are being written again are named in
    /// `refused` instead, and don't hold back the others. `None` means none
    /// were left.
    fn take(
        &self,
        mut ready: Vec<Stamp>,
        refused: &mut Vec<PathBuf>,
        cancel: &CancelToken,
    ) -> Result<Option<Record>, String> {
        let _permit = self.book.permit(cancel)?;
        // Keep each accepted handle from admission through its conversion.
        // A rejected file never enters the journal, so a later automatic
        // retry cannot compete with an earlier manual retry.
        let mut held = std::collections::VecDeque::new();
        ready.retain(|s| {
            if cancel.is_cancelled() {
                return false;
            }
            if let Some(file) = settled(s) {
                held.push_back(file);
                true
            } else {
                refused.push(s.path.clone());
                false
            }
        });
        if cancel.is_cancelled() {
            return Err("Cancelled.".into());
        }
        if ready.is_empty() {
            return Ok(None);
        }
        self.process(ready, None, Some(held), cancel).map(Some)
    }

    fn begin(&self, sources: Vec<Stamp>, dest: &Path) -> Result<Record, String> {
        let plan = Plan {
            flow: self.flow.clone(),
            sources,
            dest: dest.to_owned(),
            tree: self.tree,
        };
        let journal = if let Some(root) = &self.history {
            if !local_path(&plan.dest) || !plan.sources.iter().all(|s| local_path(&s.path)) {
                return Err("Choose local files and a local folder to save batch history.".into());
            }
            fs::create_dir_all(root).map_err(|e| e.to_string())?;
            // Independent rules can start in the same system clock tick.
            let mut stamp = nanos(SystemTime::now());
            let dir = loop {
                let path = root.join(format!("{stamp}-{}", std::process::id()));
                match fs::create_dir(&path) {
                    Ok(()) => break path,
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => stamp += 1,
                    Err(e) => return Err(e.to_string()),
                }
            };
            write_new(&dir.join("plan.toml"), &plan)?;
            Some(dir)
        } else {
            None
        };
        Ok(Record {
            name: self.flow.name.clone(),
            rows: plan
                .sources
                .into_iter()
                .map(|source| Entry {
                    source,
                    outputs: vec![],
                    error: Some("Interrupted".into()),
                    live: true,
                    dest: None,
                })
                .collect(),
            dir: plan.dest,
            flow: Some(plan.flow),
            fit_limit: None,
            tree: self.tree,
            journal,
            identity: Arc::new(()),
        })
    }

    /// Only folder rules supply read handles, in admission order.
    fn process(
        &self,
        original: Vec<Stamp>,
        retry_of: Option<&Record>,
        mut held: Option<std::collections::VecDeque<fs::File>>,
        cancel: &CancelToken,
    ) -> Result<Record, String> {
        self.meter.clear();
        let dest = self
            .opts
            .out_dir
            .clone()
            .ok_or("Choose an output folder.")?;
        // An ordinary Run's rows each check their own folder.
        let own_folders = retry_of.is_some_and(|r| r.rows.iter().all(|row| row.dest.is_some()));
        if !own_folders && !dest.is_dir() {
            return Err("Choose an existing output folder.".into());
        }
        let base = if retry_of.map_or(self.tree, |r| r.tree) {
            let paths: Vec<_> = original.iter().map(|s| s.path.clone()).collect();
            Some(common(&paths).ok_or("Choose files on one drive.")?)
        } else {
            None
        };
        // Keep the whole plan, including the original indices and journal.
        // A second retry still needs the common parent of *all* inputs.
        let mut batch = if let Some(previous) = retry_of {
            if previous.flow.as_ref() != Some(&self.flow) || previous.dir != dest {
                return Err("Choose the original workflow and destination.".into());
            }
            previous.clone()
        } else {
            self.begin(original, &dest)?
        };
        let indices: Vec<_> = batch
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                (retry_of.is_none() || (row.error.is_some() && row.source.matches())).then_some(i)
            })
            .collect();
        let total = indices.len();
        if total == 0 {
            return Err("No unchanged files to retry.".into());
        }
        let mut history_error = None;
        for (done, i) in indices.into_iter().enumerate() {
            // Rows not reached stay unfinished. A journal reads a missing
            // entry as interrupted, so there is nothing to write for them.
            if cancel.is_cancelled() {
                break;
            }
            let row = &mut batch.rows[i];
            let source = &row.source;
            self.meter.report(&source.path, done, total, 0.);
            let mut attempt = || -> Result<Vec<Stamp>, String> {
                // Release this file as soon as it finishes. Later arrivals
                // remain protected until their own turn.
                let _guard = held.as_mut().and_then(|files| files.pop_front());
                if !source.matches() {
                    return Err(CHANGED.into());
                }
                let mut opts = self.opts.clone();
                if let Some(dir) = &row.dest {
                    if !dir.is_dir() {
                        return Err(format!("Can't find the folder {}.", dir.display()));
                    }
                    opts.out_dir = Some(dir.clone());
                }
                if let Some(root) = &base {
                    let rel = source
                        .path
                        .parent()
                        .ok_or("Choose a file.")?
                        .strip_prefix(root)
                        .map_err(|e| e.to_string())?;
                    opts.out_dir = Some(folder(&dest, rel)?);
                }
                let paths = self
                    .flow
                    .run(
                        &self.kiln,
                        &source.path,
                        &opts,
                        &mut |progress| {
                            if let kiln_core::Progress::Fraction(f) = progress {
                                self.meter.report(&source.path, done, total, f);
                            }
                        },
                        cancel,
                    )
                    .map_err(|e| e.to_string())?;
                // The files are saved. Failing to identify one must never
                // offer the input for another copy.
                Ok(paths.iter().map(|p| Stamp::placed(p)).collect())
            };
            let (outputs, error) = match attempt() {
                Ok(v) => (v, None),
                Err(_) if cancel.is_cancelled() => break,
                Err(e) => (vec![], Some(e)),
            };
            if !cancel.is_cancelled() {
                self.meter.report(&source.path, done + 1, total, 0.);
            }
            row.outputs = outputs;
            row.error = error;
            row.live = true;
            if let Some(dir) = &batch.journal {
                let name = if retry_of.is_none() {
                    format!("{i}.toml")
                } else if row.error.is_none() {
                    format!("recovered-{i}.toml")
                } else {
                    continue;
                };
                if !dir
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_dir() && ordinary(&m))
                {
                    history_error = Some("The history folder changed.".to_owned());
                    break;
                }
                if let Err(e) = write_new(&dir.join(name), row) {
                    history_error = Some(e);
                    break;
                }
            }
        }
        self.book.add(batch.clone());
        if let Some(e) = history_error {
            return Err(format!(
                "Couldn't update saved history. Check History and results. {e}"
            ));
        }
        Ok(batch)
    }
}

pub(super) struct Watch {
    busy: Arc<AtomicBool>,
    meter: super::meter::Meter,
    input: String,
    output: String,
    ext: String,
    pub cancel: CancelToken,
    pub(super) status: Arc<Mutex<String>>,
    reported: String,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.pause()
    }
}
// None means the name was present but could not be inspected. It is not
// evidence of removal. Never use a partial directory listing as a baseline.
type Scan = HashMap<PathBuf, Option<Stamp>>;

fn scan(path: &Path, ext: &str) -> Result<Scan, String> {
    let mut found = HashMap::new();
    for item in fs::read_dir(path).map_err(|e| e.to_string())? {
        let p = item.map_err(|e| e.to_string())?.path();
        if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
            || p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(['.', '~']))
        {
            continue;
        }
        let stamp = Stamp::read(&p).ok();
        found.insert(p, stamp);
    }
    Ok(found)
}

struct Arrivals {
    previous: Scan,
    handled: HashMap<PathBuf, Option<String>>,
}
impl Arrivals {
    fn new(existing: Scan) -> Self {
        Self {
            handled: existing
                .iter()
                .map(|(p, s)| (p.clone(), s.as_ref().and_then(|s| s.id.clone())))
                .collect(),
            previous: existing,
        }
    }
    /// The files that are new, whole and closed. Each is offered again until
    /// `accept` says it was taken.
    fn update(&mut self, next: Scan) -> Vec<Stamp> {
        self.handled.retain(|p, _| next.contains_key(p));
        let mut ready = vec![];
        for (p, stamp) in &next {
            let Some(s) = stamp else { continue };
            if let Some(id) = self.handled.get_mut(p) {
                // An unreadable file at startup was already there. Adopt
                // its first readable ID without converting it.
                if id.is_none() {
                    id.clone_from(&s.id);
                }
                if *id == s.id {
                    continue;
                }
            }
            if s.bytes == 0 || self.previous.get(p) != Some(stamp) {
                continue;
            }
            // Only accept the file we saw twice, after writers let go.
            if settled(s).is_some() {
                ready.push(s.clone());
            }
        }
        self.previous = next;
        ready
    }
    /// `ready` went to the export, which turned `refused` away. Those must
    /// be seen unchanged twice again, as any new file.
    fn accept(&mut self, ready: Vec<Stamp>, refused: &[PathBuf]) {
        let refused: std::collections::HashSet<_> = refused.iter().collect();
        for s in ready {
            if refused.contains(&s.path) {
                self.previous.remove(&s.path);
            } else {
                self.handled.insert(s.path, s.id);
            }
        }
    }
}
fn canonical(p: &Path) -> Result<String, String> {
    let full = fs::canonicalize(p).map_err(|e| e.to_string())?;
    let key = full.to_string_lossy().to_lowercase();
    if key.starts_with(r"\\?\unc\") {
        return Err("Choose a local folder.".into());
    }
    Ok(key)
}
impl Watch {
    pub(super) fn busy(&self) -> bool {
        self.running() && self.busy.load(Ordering::Relaxed)
    }

    pub(super) fn pause(&self) {
        self.cancel.cancel();
        if let Some(t) = self.thread.as_ref() {
            t.thread().unpark();
        }
    }

    /// Stop, and hand over the worker so a quit can wait for it.
    pub(super) fn end(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.pause();
        self.thread.take()
    }

    pub(super) fn message(&self) -> String {
        self.meter.line().unwrap_or_else(|| {
            self.status
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
        })
    }
    pub(super) fn running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    // Only check worker state here. The dialog never scans a folder.
    pub fn refresh(watches: &mut Vec<Self>, force: bool) -> Option<String> {
        let mut stopped = None;
        let mut update = None;
        watches.retain_mut(|w| {
            let active = w.running();
            if w.cancel.is_cancelled() {
                return active;
            }
            let text = w.message();
            if !active {
                stopped = Some(text);
            } else if force || w.reported != text {
                w.reported.clone_from(&text);
                update = Some(text);
            }
            active
        });
        let line = stopped.or(update)?;
        // Cancelled workers can still be finishing their last job. Keep
        // them in the conflict checks until they exit, but don't report
        // them as actively watching a folder.
        let active = watches.iter().filter(|w| !w.cancel.is_cancelled()).count();
        Some(match active {
            0 => line,
            1 => format!("1 active rule. {line}"),
            n => format!("{n} active rules. {line}"),
        })
    }
    /// `stopped` is told why, on the worker, if the rule ends by itself.
    pub fn start(
        path: PathBuf,
        ext: String,
        export: Export,
        existing: &[Watch],
        stopped: impl FnOnce(String) + Send + 'static,
    ) -> Result<Self, String> {
        let dest = export
            .opts
            .out_dir
            .as_ref()
            .ok_or("Choose an output folder.")?;
        for dir in [&path, dest] {
            let metadata = dir.symlink_metadata().map_err(|e| e.to_string())?;
            if !metadata.is_dir()
                || !ordinary(&metadata)
                || dir.to_string_lossy().starts_with(r"\\")
            {
                return Err("Choose local folders without links.".into());
            }
        }
        let root = canonical(&path)?;
        let output = canonical(dest)?;
        if root == output {
            return Err("Use a separate folder for the results.".into());
        }
        for w in existing.iter().filter(|w| w.running()) {
            if w.input == root && w.ext.eq_ignore_ascii_case(&ext) {
                return Err("This folder already has a rule for those files.".into());
            }
            if w.output == root || w.input == output {
                return Err(
                    "A rule can't save into a watched folder. Choose separate folders.".into(),
                );
            }
        }
        let keys = (root.clone(), output.clone(), ext.clone());
        let mut seen = Arrivals::new(scan(&path, &ext)?);
        let cancel = CancelToken::new();
        let stop = cancel.clone();
        let folder = path;
        let name = folder
            .file_name()
            .unwrap_or(folder.as_os_str())
            .to_string_lossy();
        let name = if name.chars().count() > 32 {
            format!("{}…", name.chars().take(31).collect::<String>())
        } else {
            name.into_owned()
        };
        let watching = format!("Watching {name} for new {} files.", ext.to_uppercase());
        let status = Arc::new(Mutex::new(watching.clone()));
        let line = status.clone();
        let meter = export.meter.clone();
        let busy = Arc::new(AtomicBool::new(false));
        let processing = busy.clone();
        let thread = kiln_core::spawn_worker("Kiln folder rule", move || {
            let mut interrupted = false;
            let mut failure = None;
            while !stop.is_cancelled() {
                std::thread::park_timeout(Duration::from_secs(3));
                if stop.is_cancelled() {
                    break;
                }
                let mut check = || {
                    if canonical(&folder).as_ref() != Ok(&root) {
                        return Err("Check the input folder and restart the rule.".into());
                    }
                    if canonical(dest_of(&export)?).as_ref() != Ok(&output) {
                        return Err("Check the output folder and restart the rule.".into());
                    }
                    let next = match scan(&folder, &ext) {
                        Ok(next) => next,
                        Err(_) => {
                            interrupted = true;
                            seen.previous.clear();
                            *line.lock().unwrap() = format!("Couldn't check {name}. Trying again…");
                            return Ok(None);
                        }
                    };
                    if interrupted {
                        interrupted = false;
                        *line.lock().unwrap() = watching.clone();
                    }
                    let ready = seen.update(next);
                    if ready.is_empty() {
                        return Ok(None);
                    }
                    let mut refused = vec![];
                    processing.store(true, Ordering::Relaxed);
                    let result = export.take(ready.clone(), &mut refused, &stop);
                    processing.store(false, Ordering::Relaxed);
                    seen.accept(ready, &refused);
                    export.meter.clear();
                    result
                };
                match check() {
                    Ok(None) => {}
                    Ok(Some(record)) => *line.lock().unwrap() = record.label(),
                    // Paused, not failed.
                    Err(_) if stop.is_cancelled() => break,
                    Err(e) => {
                        failure = Some(format!("Stopped watching {name}. {e}"));
                        break;
                    }
                }
            }
            if let Some(message) = failure {
                line.lock().unwrap().clone_from(&message);
                stopped(message);
            }
        })
        .map_err(|e| e.to_string())?;
        Ok(Self {
            meter,
            busy,
            input: keys.0,
            output: keys.1,
            ext: keys.2,
            cancel,
            status,
            reported: String::new(),
            thread: Some(thread),
        })
    }
}
fn dest_of(export: &Export) -> Result<&Path, String> {
    export
        .opts
        .out_dir
        .as_deref()
        .ok_or_else(|| "Choose an output folder.".into())
}

#[cfg(test)]
mod tests;
