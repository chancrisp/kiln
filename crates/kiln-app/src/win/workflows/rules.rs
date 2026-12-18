//! Folder rules are local to this PC. A portable workflow never contains
//! a path or grants permission to watch a folder.
use super::*;
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::Path, sync::Mutex};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    input: PathBuf,
    output: PathBuf,
    ext: String,
    flow: Workflow,
    tree: bool,
    history: bool,
}

impl Spec {
    fn validate(&self, kiln: &Kiln) -> Result<(), String> {
        self.flow.validate(kiln)?;
        if !activity::local_path(&self.input)
            || !activity::local_path(&self.output)
            || self.input == self.output
            || self.ext.is_empty()
            || !self.ext.chars().all(|c| c.is_ascii_alphanumeric())
            || !self
                .flow
                .accepts(kiln, &Path::new("input").with_extension(&self.ext))
        {
            return Err("Check the folders, file type and steps in this rule.".into());
        }
        Ok(())
    }
    fn export(&self, editor: &Editor) -> Result<Export, String> {
        self.validate(&editor.kiln)?;
        let mut opts = editor.settings.options();
        opts.out_dir = Some(self.output.clone());
        Ok(Export {
            kiln: editor.kiln.clone(),
            book: editor.state.book.clone(),
            flow: self.flow.clone(),
            opts,
            tree: self.tree,
            history: if self.history {
                Some(activity::history_dir().ok_or("Can't find the local history folder.")?)
            } else {
                None
            },
            meter: Meter::default(),
        })
    }
}

struct Entry {
    spec: Spec,
    remembered: bool,
    paused: bool,
    // Keep the final status even when refresh has reaped a failed worker.
    status: Option<Arc<Mutex<String>>>,
}
impl Entry {
    fn worker<'a>(&self, workers: &'a [Watch]) -> Option<&'a Watch> {
        let line = self.status.as_ref()?;
        workers
            .iter()
            .find(|w| Arc::ptr_eq(&w.status, line) && w.running())
    }
    fn state(&self, workers: &[Watch]) -> &'static str {
        match self.worker(workers) {
            Some(w) if w.cancel.is_cancelled() => "Pausing",
            Some(_) => "Active",
            None if !self.paused => "Stopped",
            None => "Paused",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u8,
    rules: Vec<Spec>,
}
const MAX_BYTES: u64 = 4 * 1024 * 1024;

fn read(path: &Path) -> Result<Option<String>, String> {
    let meta = match path.symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err("Can't read the saved folder rules.".into());
    }
    let mut text = String::new();
    fs::File::open(path)
        .and_then(|f| f.take(MAX_BYTES + 1).read_to_string(&mut text))
        .map_err(|e| e.to_string())?;
    if text.len() as u64 > MAX_BYTES {
        return Err("The folder rules file is too large.".into());
    }
    Ok(Some(text))
}

#[derive(Default)]
pub(super) struct Rules {
    pub(super) workers: Vec<Watch>,
    entries: Vec<Entry>,
    store: Option<(PathBuf, Option<String>)>,
}
impl Rules {
    pub(super) fn open(&mut self, kiln: &Kiln, path: PathBuf) -> Result<(), String> {
        if self.store.is_some() {
            return Ok(());
        }
        let original = read(&path)?;
        if let Some(data) = &original {
            let saved: Saved = toml::from_str(data)
                .map_err(|e| format!("Can't read the saved folder rules. {}", e.message()))?;
            if saved.version != 1 {
                return Err("This version of Kiln can't read these folder rules.".into());
            }
            for spec in &saved.rules {
                spec.validate(kiln)?;
            }
            self.entries
                .extend(saved.rules.into_iter().map(|spec| Entry {
                    spec,
                    remembered: true,
                    paused: true,
                    status: None,
                }));
        }
        self.store = Some((path, original));
        Ok(())
    }

    pub(super) fn start(
        &mut self,
        input: PathBuf,
        ext: String,
        export: Export,
    ) -> Result<(), String> {
        let spec = Spec {
            input,
            ext,
            output: export
                .opts
                .out_dir
                .clone()
                .ok_or("Choose an output folder.")?,
            flow: export.flow.clone(),
            tree: export.tree,
            history: export.history.is_some(),
        };
        spec.validate(&export.kiln)?;
        if self.entries.iter().any(|e| e.spec == spec) {
            return Err("This rule already exists. Open Folder rules to manage it.".into());
        }
        let w = Watch::start(spec.input.clone(), spec.ext.clone(), export, &self.workers)?;
        self.entries.push(Entry {
            spec,
            remembered: false,
            paused: false,
            status: Some(w.status.clone()),
        });
        self.workers.push(w);
        Ok(())
    }
    fn resume(&mut self, i: usize, editor: &Editor) -> Result<(), String> {
        let entry = &mut self.entries[i];
        if entry.worker(&self.workers).is_some() {
            return Err("Wait for the rule to finish pausing.".into());
        }
        let spec = &entry.spec;
        let w = Watch::start(
            spec.input.clone(),
            spec.ext.clone(),
            spec.export(editor)?,
            &self.workers,
        )?;
        entry.paused = false;
        entry.status = Some(w.status.clone());
        self.workers.push(w);
        Ok(())
    }
    fn pause(&mut self, i: usize) {
        let entry = &mut self.entries[i];
        if let Some(w) = entry.worker(&self.workers) {
            w.pause();
        }
        entry.paused = true;
    }
    fn remember(&mut self, i: usize, on: bool) -> Result<(), String> {
        if self.entries[i].remembered == on {
            return Ok(());
        }
        let (path, expected) = self
            .store
            .as_mut()
            .ok_or("Can't save folder rules on this PC.")?;
        let saved = Saved {
            version: 1,
            rules: self
                .entries
                .iter()
                .enumerate()
                .filter(|(j, e)| if *j == i { on } else { e.remembered })
                .map(|(_, e)| e.spec.clone())
                .collect(),
        };
        let text = toml::to_string_pretty(&saved).map_err(|e| e.to_string())?;
        if text.len() as u64 > MAX_BYTES {
            return Err("Too many saved folder rules.".into());
        }
        if read(path)? != *expected {
            return Err("The saved rules changed. Restart Kiln to reload them.".into());
        }
        crate::settings::write_text(path, &text).map_err(|e| e.to_string())?;
        *expected = Some(text);
        self.entries[i].remembered = on;
        Ok(())
    }
    fn remove(&mut self, i: usize) -> Result<(), String> {
        self.remember(i, false)?;
        self.pause(i);
        self.entries.remove(i);
        Ok(())
    }
}

// The timer updates status without changing the selected rule, scroll
// position in the details, or the keyboard user's text selection.
pub(super) struct FolderList<'a> {
    pub editor: &'a Editor,
    rows: Vec<String>,
    details: String,
    line: String,
}
impl<'a> FolderList<'a> {
    pub fn new(editor: &'a Editor) -> Self {
        Self {
            editor,
            rows: vec![],
            details: String::new(),
            line: String::new(),
        }
    }
    pub fn draw(&mut self, h: HWND) {
        let rules = self.editor.state.rules.borrow();
        let rows = rules
            .entries
            .iter()
            .map(|entry| {
                let spec = &entry.spec;
                let folder = spec
                    .input
                    .file_name()
                    .unwrap_or(spec.input.as_os_str())
                    .to_string_lossy();
                format!(
                    "{}   ·   {}   ·   {}   ·   {}",
                    entry.state(&rules.workers),
                    folder,
                    spec.ext.to_uppercase(),
                    spec.flow.name
                )
            })
            .collect::<Vec<_>>();
        let selected =
            (msg(h, 611, LB_GETCURSEL, 0, 0).max(0) as usize).min(rows.len().saturating_sub(1));
        if rows != self.rows {
            let top = msg(h, 611, LB_GETTOPINDEX, 0, 0).max(0) as usize;
            msg(h, 611, LB_RESETCONTENT, 0, 0);
            for row in &rows {
                append(h, 611, row);
            }
            msg(h, 611, LB_SETCURSEL, selected, 0);
            msg(h, 611, LB_SETTOPINDEX, top, 0);
            self.rows = rows;
        }
        let entry = rules.entries.get(selected);
        let current = entry.and_then(|e| e.worker(&rules.workers));
        let pausing = current.is_some_and(|w| w.cancel.is_cancelled());
        let any_active = rules
            .workers
            .iter()
            .any(|w| w.running() && !w.cancel.is_cancelled());
        if entry.is_none() {
            for id in [613, 614, 615] {
                transfer_focus(h, id, 611);
            }
        } else if pausing {
            transfer_focus(h, 614, 611);
        }
        if !any_active {
            transfer_focus(h, 617, 611);
        }
        enable(h, 613, entry.is_some() && rules.store.is_some());
        enable(h, 614, entry.is_some() && !pausing);
        enable(h, 615, entry.is_some());
        enable(h, 617, any_active);
        let title = if current.is_some() || entry.is_none() {
            "&Pause"
        } else {
            "&Resume"
        };
        if get(h, 614) != title {
            set(h, 614, title);
        }
        let remember = usize::from(entry.is_some_and(|e| e.remembered));
        if msg(h, 613, BM_GETCHECK, 0, 0) as usize != remember {
            msg(h, 613, BM_SETCHECK, remember, 0);
        }
        let (details, line) = if let Some(e) = entry {
            let s = &e.spec;
            let history = if s.history { "On" } else { "Off" };
            let details = format!(
                "Watch   {}\r\nSave to   {}\r\n{}   ·   {}\r\nBatch history   {history}",
                s.input.display(),
                s.output.display(),
                s.flow.name,
                s.flow.summary()
            );
            let line = match current {
                Some(_) if pausing => "Pausing…".to_string(),
                Some(w) => w.message(),
                None if e.paused => {
                    "Resume to watch for new files. Existing files will be skipped.".into()
                }
                None => e
                    .status
                    .as_ref()
                    .map(|s| s.lock().unwrap_or_else(|p| p.into_inner()).clone())
                    .unwrap_or_default(),
            };
            (details, line)
        } else {
            ("No folder rules.".into(), String::new())
        };
        if self.details != details {
            set(h, 612, &details);
            self.details = details;
        }
        let line = if rules.store.is_none() {
            "Can't save rules on this PC. Session rules are still available.".into()
        } else {
            line
        };
        if self.line != line {
            set(h, 616, &line);
            self.line = line;
        }
    }
    pub fn command(
        &mut self,
        h: HWND,
        id: usize,
        code: usize,
        ask: impl FnOnce(&str, &str) -> bool,
    ) -> Result<(), String> {
        if id == 617 {
            let mut rules = self.editor.state.rules.borrow_mut();
            for i in 0..rules.entries.len() {
                if rules.entries[i].worker(&rules.workers).is_some() {
                    rules.pause(i);
                }
            }
            drop(rules);
            self.draw(h);
            return Ok(());
        }
        if id == 611 && code == LBN_SELCHANGE as usize {
            self.line.clear();
            self.draw(h);
            return Ok(());
        }
        if !matches!(id, 613..=615) {
            return Ok(());
        }
        let i = msg(h, 611, LB_GETCURSEL, 0, 0) as usize;
        let spec = {
            let rules = self.editor.state.rules.borrow();
            let entry = rules.entries.get(i).ok_or("Choose a folder rule.")?;
            match id {
                614 if entry.worker(&rules.workers).is_none() => Some(entry.spec.clone()),
                615 => Some(entry.spec.clone()),
                _ => None,
            }
        };
        if let Some(s) = &spec {
            let (prompt, action) = if id == 614 {
                let question = format!(
                    "Resume “{}” for new {} files in {}?\r\n\r\nSave copies in {}. Existing files will be skipped.",
                    s.flow.name, s.ext.to_uppercase(), s.input.display(), s.output.display()
                );
                (question, "Resume")
            } else {
                (
                    format!(
                        "Remove the rule for {}? Files already saved will stay in place.",
                        s.input.display()
                    ),
                    "Remove",
                )
            };
            if !ask(&prompt, action) {
                return Ok(());
            }
        }
        let mut rules = self.editor.state.rules.borrow_mut();
        let outcome = match id {
            613 => rules.remember(i, msg(h, 613, BM_GETCHECK, 0, 0) == 1),
            614 if spec.is_some() => rules.resume(i, self.editor),
            614 => {
                rules.pause(i);
                Ok(())
            }
            _ => rules.remove(i),
        };
        drop(rules);
        set(h, 616, "");
        self.line.clear();
        self.draw(h);
        if id == 613 && outcome.is_ok() {
            set(
                h,
                616,
                if msg(h, 613, BM_GETCHECK, 0, 0) == 1 {
                    "Saved on this PC. This rule will be paused when Kiln restarts."
                } else {
                    "This rule will be forgotten when Kiln quits."
                },
            );
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for(mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "folder rule timed out"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    #[test]
    fn rules_pause_independently_and_only_remember_the_chosen_folders() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let path = root.join("rules.toml");
        let kiln = Arc::new(Kiln::new());
        let mut rules = Rules::default();
        let editor = Editor {
            kiln: kiln.clone(),
            settings: Settings::default(),
            library: root.join("workflows"),
            rule_file: Some(path.clone()),
            state: State::default(),
            last: None,
            prefill: None,
            task: None,
            paths: vec![],
            selected: 0,
            steps: vec![],
            flows: vec![],
            next: vec![],
            choice: Choice::Close,
        };
        rules.open(&kiln, path.clone()).unwrap();
        let job = |n: &str| {
            let input = root.join(n);
            let output = root.join(format!("{n}-out"));
            fs::create_dir(&input).unwrap();
            fs::create_dir(&output).unwrap();
            let mut opts = editor.settings.options();
            opts.out_dir = Some(output);
            let flow = Workflow::new(n.into(), vec![WorkflowStep::convert("jpg", &opts)], false);
            let export = Export {
                kiln: kiln.clone(),
                book: editor.state.book.clone(),
                flow,
                opts,
                history: None,
                meter: Meter::default(),
                tree: false,
            };
            (input, export)
        };
        let (a, one) = job("first");
        let (b, two) = job("second");
        rules.start(a.clone(), "png".into(), one).unwrap();
        rules.start(b.clone(), "png".into(), two).unwrap();
        assert!(!path.exists());
        rules.remember(0, true).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("second"));
        rules.pause(0);
        wait_for(|| {
            Watch::refresh(&mut rules.workers, false);
            rules.entries[0].state(&rules.workers) == "Paused"
        });
        assert_eq!(rules.entries[1].state(&rules.workers), "Active");
        let image = include_bytes!("../../../../../tests/fixtures/photo.png");
        fs::write(a.join("during.png"), image).unwrap();
        fs::write(b.join("active.png"), image).unwrap();
        rules.resume(0, &editor).unwrap();
        fs::write(a.join("after.png"), image).unwrap();
        wait_for(|| {
            root.join("first-out/after.jpg").is_file()
                && root.join("second-out/active.jpg").is_file()
        });
        assert!(!root.join("first-out/during.jpg").exists());
        rules.remove(1).unwrap();
        drop(rules);
        let mut reopened = Rules::default();
        reopened.open(&kiln, path.clone()).unwrap();
        assert_eq!(reopened.entries.len(), 1);
        assert_eq!(reopened.entries[0].spec.input, a);
        assert!(reopened.workers.is_empty());
        assert_eq!(reopened.entries[0].state(&reopened.workers), "Paused");
        reopened.open(&kiln, path.clone()).unwrap();
        assert_eq!(reopened.entries.len(), 1);
        assert!(reopened.entries[0].remembered);
        reopened.remove(0).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("first"));
        let (input, export) = job("third");
        reopened.start(input, "png".into(), export).unwrap();
        fs::write(&path, b"foreign data").unwrap();
        assert!(reopened.remember(0, true).is_err());
        assert!(!reopened.entries[0].remembered);
        assert_eq!(fs::read(&path).unwrap(), b"foreign data");
        assert!(Rules::default().open(&kiln, path).is_err());
    }
}
