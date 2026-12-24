//! The workflow dialog runs as an effect, outside the app's mutable borrow.
mod activity;
mod manage;
mod meter;
use meter::Meter;
mod compare;
#[cfg(test)]
mod controls;
pub(super) mod notice;
pub(super) mod picker;
mod results;
mod rules;
mod skin;
pub(super) use skin::Scope as DialogTheme;

use super::{system, App, Effect};
pub(super) use activity::Stamp;
use activity::{Book, Export, Finished, Record, Watch};
use kiln_core::{CancelToken, JobId};
use std::rc::Rc;

#[derive(Clone, Default)]
pub(super) struct State {
    book: Book,
    pending: Rc<RefCell<Vec<Pending>>>,
    rules: Rc<RefCell<rules::Rules>>,
}
/// An ordinary Run until its last file ends. Each outcome is taken from the
/// job's own news: by then the row may hold a later job's.
struct Pending {
    flow: Arc<Workflow>,
    sources: Sources,
    files: Vec<Tracked>,
}
/// The inputs' identities as the batch started, read on a worker.
type Slots = Arc<[std::sync::OnceLock<Stamp>]>;
pub(super) struct Sources {
    slots: Slots,
    reader: Option<std::thread::JoinHandle<()>>,
}
impl Sources {
    fn capture(slots: &Slots, index: usize, path: &Path) {
        slots[index]
            .get_or_init(|| Stamp::read(path).unwrap_or_else(|_| Stamp::unverified(path, 0)));
    }
    pub(super) fn before(&self, index: usize, path: PathBuf) -> Box<dyn FnOnce() + Send> {
        let slots = self.slots.clone();
        Box::new(move || Self::capture(&slots, index, &path))
    }
}
struct Tracked {
    job: JobId,
    path: PathBuf,
    dest: PathBuf,
    outcome: Outcome,
}
enum Outcome {
    Working,
    /// Held results, each with where it was saved once it is.
    Held(Vec<HeldFile>),
    Ended(Result<Vec<Stamp>, String>),
}
struct HeldFile {
    path: PathBuf,
    export: Option<u64>,
    saved: Option<Stamp>,
}
type Stamps = HashMap<PathBuf, Stamp>;
fn stamp_of(stamps: &Stamps, path: &Path) -> Stamp {
    stamps
        .get(path)
        .cloned()
        .unwrap_or_else(|| Stamp::unverified(path, 0))
}
impl Outcome {
    fn finished(self) -> Option<Result<Vec<Stamp>, String>> {
        match self {
            Outcome::Working => None,
            // One that couldn't be saved is still held by its row.
            Outcome::Held(files) => files
                .into_iter()
                .map(|file| file.saved)
                .collect::<Option<Vec<_>>>()
                .map(Ok),
            Outcome::Ended(result) => Some(result),
        }
    }
}

enum Output {
    Results(Record),
    History(Vec<Record>),
}
struct Task {
    meter: Meter,
    cancel: CancelToken,
    worker: std::thread::JoinHandle<Result<Output, String>>,
}
impl Task {
    /// The dialog went with the window. Give the export a moment to stop.
    fn stop(self) {
        self.cancel.cancel();
        let until = std::time::Instant::now() + super::COPIES_STOP;
        while !self.worker.is_finished() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}
const WATCH_STATUS: usize = 43;
impl State {
    fn job_ended(&self, id: JobId, state: &crate::model::JobState, stamps: &Stamps) {
        use crate::model::JobState;
        let mut pending = self.pending.borrow_mut();
        let Some(file) = pending
            .iter_mut()
            .flat_map(|p| &mut p.files)
            .find(|f| f.job == id)
        else {
            return;
        };
        file.outcome = match state {
            JobState::Done {
                outputs,
                saved: None,
                ..
            } => Outcome::Held(
                outputs
                    .iter()
                    .map(|p| HeldFile {
                        path: p.clone(),
                        export: None,
                        saved: None,
                    })
                    .collect(),
            ),
            JobState::Done { outputs, .. } => {
                Outcome::Ended(Ok(outputs.iter().map(|p| stamp_of(stamps, p)).collect()))
            }
            JobState::Failed { message, .. } => Outcome::Ended(Err(message.clone())),
            JobState::Cancelled => Outcome::Ended(Err("Cancelled".into())),
            _ => return,
        };
    }
    /// Bind each held file to its delivery before its name can be reused.
    pub(super) fn saving(&self, id: u64, paths: &[PathBuf]) {
        let mut pending = self.pending.borrow_mut();
        if pending.is_empty() {
            return;
        }
        let mut paths: HashSet<_> = paths.iter().collect();
        for file in pending.iter_mut().rev().flat_map(|p| &mut p.files) {
            if let Outcome::Held(files) = &mut file.outcome {
                for f in files {
                    if f.saved.is_none() && f.export.is_none() && paths.remove(&f.path) {
                        f.export = Some(id);
                    }
                }
            }
            if paths.is_empty() {
                break;
            }
        }
    }
    fn saved(&self, id: u64, moved: &[(PathBuf, Option<PathBuf>)], stamps: &Stamps) {
        let mut pending = self.pending.borrow_mut();
        if pending.is_empty() {
            return;
        }
        let moved: HashMap<_, _> = moved.iter().map(|(p, to)| (p, to)).collect();
        for file in pending.iter_mut().flat_map(|p| &mut p.files) {
            if let Outcome::Held(files) = &mut file.outcome {
                for f in files.iter_mut().filter(|f| f.export == Some(id)) {
                    f.export = None;
                    if let Some(Some(to)) = moved.get(&f.path) {
                        f.saved = Some(stamp_of(stamps, to));
                    }
                }
            }
        }
    }
    /// Put the batches with nothing left to run or save in the history.
    fn settle(
        &self,
        running: impl Fn(JobId) -> bool,
        holding: impl Fn(&Path, &Path) -> bool,
        listed: impl Fn(&Path) -> bool,
    ) {
        let all = std::mem::take(&mut *self.pending.borrow_mut());
        for batch in all {
            let busy = batch.files.iter().any(|f| match &f.outcome {
                Outcome::Working => running(f.job),
                Outcome::Held(files) => files.iter().any(|h| {
                    h.export.is_some() || (h.saved.is_none() && holding(&f.path, &h.path))
                }),
                Outcome::Ended(_) => false,
            });
            if busy {
                self.pending.borrow_mut().push(batch);
                continue;
            }
            let finished: Vec<_> = batch
                .files
                .into_iter()
                .enumerate()
                .filter_map(|(index, f)| {
                    let mut result = f.outcome.finished()?;
                    // A result listed since is a source now.
                    if let Ok(stamps) = &mut result {
                        stamps.retain(|s| !listed(&s.path));
                        if stamps.is_empty() {
                            return None;
                        }
                    }
                    Some((index, f.path, f.dest, result))
                })
                .collect();
            if finished.is_empty() {
                continue;
            }
            // A queued cancellation can beat the initial read. Wait only
            // for that original worker, never reopen the path at completion.
            let Sources { slots, reader } = batch.sources;
            let waiting = finished.iter().any(|(i, ..)| slots[*i].get().is_none());
            let book = self.book.clone();
            let record = move || {
                let rows = finished
                    .into_iter()
                    .map(|(index, path, dest, result)| Finished {
                        source: slots[index]
                            .get()
                            .filter(|s| s.path == path)
                            .cloned()
                            .unwrap_or_else(|| Stamp::unverified(&path, 0)),
                        dest,
                        result,
                    })
                    .collect();
                book.remember(batch.flow, rows);
            };
            if let Some(reader) = reader.filter(|_| waiting) {
                let _ = kiln_core::spawn_worker("Kiln workflow history", move || {
                    let _ = reader.join();
                    record();
                });
            } else {
                record();
            }
        }
    }
    pub(super) fn rule_busy(&self) -> bool {
        self.rules
            .try_borrow()
            .is_ok_and(|r| r.workers.iter().any(Watch::busy))
    }

    /// Stop the folder rules, without waiting.
    pub(super) fn cancel_rules(&self) {
        self.rules.borrow().cancel();
    }
    /// Stop the folder rules, for a quit to wait on.
    pub(super) fn end_rules(&self) -> Vec<std::thread::JoinHandle<()>> {
        self.rules.borrow_mut().end()
    }

    #[cfg(test)]
    pub(super) fn latest_outputs(&self) -> Option<Vec<PathBuf>> {
        self.book.list().first().map(Record::outputs)
    }

    fn watch_status(&self, h: HWND, force: bool) {
        let (message, active) = {
            let mut rules = self.rules.borrow_mut();
            let line = Watch::refresh(&mut rules.workers, force);
            (line, !rules.workers.is_empty())
        };
        if force || !active {
            unsafe {
                if active {
                    SetTimer(Some(h), WATCH_STATUS, 1000, None);
                } else {
                    let _ = KillTimer(Some(h), WATCH_STATUS);
                }
            }
        }
        if let Some(line) = message {
            set(h, 110, &line);
        }
    }
}
use crate::{settings::Settings, wheel::Action};
use kiln_core::{
    workflow::{library_dir, load_library, Workflow, WorkflowStep},
    Kiln, Tool,
};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};
use windows::{
    core::{HSTRING, PCWSTR},
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
};

pub(super) type Catalog = Vec<Arc<Workflow>>;
pub(super) fn refresh(kiln: &Arc<Kiln>, wake: &super::channel::Wake) {
    if cfg!(test) {
        return;
    }
    let wake = wake.clone();
    let kiln = kiln.clone();
    let _ = kiln_core::spawn_worker("Kiln workflows", move || {
        wake.send(super::channel::Event::Workflows(catalog(&kiln)));
    });
}
fn catalog(kiln: &Kiln) -> Catalog {
    if cfg!(test) {
        return vec![];
    }
    library_dir()
        .and_then(|dir| load_library(kiln, &dir))
        .map(|(flows, _)| flows.into_iter().map(Arc::new).collect())
        .unwrap_or_default()
}

pub(super) enum Choice {
    Close,
    Run(Arc<Workflow>),
    Error(String),
}
enum Next {
    Last(Box<WorkflowStep>),
    Convert(String),
    Tool(Tool),
}
pub(super) struct Editor {
    state: State,
    task: Option<Task>,
    library: PathBuf,
    rule_file: Option<PathBuf>,
    prefill: Option<WorkflowStep>,
    kiln: Arc<Kiln>,
    settings: Settings,
    paths: Vec<PathBuf>,
    selected: usize,
    flows: Catalog,
    steps: Vec<WorkflowStep>,
    next: Vec<Next>,
    last: Option<WorkflowStep>,
    choice: Choice,
}

impl App {
    pub(super) fn remember_workflows(&mut self) {
        self.workflow_state.settle(
            |id| self.work.jobs.contains_key(&id),
            |input, held| {
                self.files
                    .index_of(input)
                    .and_then(|i| self.files.entries()[i].held())
                    .is_some_and(|paths| paths.iter().any(|p| p == held))
            },
            |p| self.files.index_of(p).is_some(),
        );
    }
    /// Identify a workflow's inputs as its batch starts, off this thread.
    pub(super) fn workflow_sources(action: &Action, paths: &[PathBuf]) -> Option<Sources> {
        if !matches!(action, Action::Workflow(_)) {
            return None;
        }
        // Start identifying queued inputs immediately, including jobs that
        // may be cancelled before running. A fast worker also calls capture
        // before its conversion, so history can never adopt a later file.
        let slots: Slots = (0..paths.len()).map(|_| Default::default()).collect();
        let eager = slots.clone();
        let paths = paths.to_vec();
        let reader = kiln_core::spawn_worker("Kiln workflow inputs", move || {
            for (index, path) in paths.iter().enumerate() {
                if Arc::strong_count(&eager) == 1 {
                    break;
                }
                Sources::capture(&eager, index, path);
            }
        })
        .ok();
        Some(Sources { slots, reader })
    }
    /// Follow the jobs of a workflow, one for each of its files, in order.
    pub(super) fn track_workflow(
        &mut self,
        action: &Action,
        sources: Option<Sources>,
        jobs: Vec<(JobId, PathBuf)>,
    ) {
        let (Action::Workflow(flow), Some(sources)) = (action, sources) else {
            return;
        };
        let chosen = self.prefs.settings.save_to.as_deref();
        let files = jobs
            .into_iter()
            .map(|(job, path)| Tracked {
                job,
                dest: chosen
                    .or(path.parent())
                    .unwrap_or(Path::new("."))
                    .to_owned(),
                path,
                outcome: Outcome::Working,
            })
            .collect();
        self.workflow_state.pending.borrow_mut().push(Pending {
            flow: flow.clone(),
            sources,
            files,
        });
    }
    pub(super) fn workflow_ended(&self, id: JobId, state: &crate::model::JobState) {
        self.workflow_state.job_ended(id, state, &self.work.results);
    }
    pub(super) fn workflow_saved(&self, id: u64, moved: &[(PathBuf, Option<PathBuf>)]) {
        self.workflow_state.saved(id, moved, &self.work.results);
    }

    /// The saved workflows were read again, or a folder rule stopped.
    pub(super) fn workflows_arrived(&mut self, flows: Catalog) {
        if self.workflows != flows {
            self.workflows = flows;
            self.restock_workflows();
        }
        let stopped = self.workflow_state.rules.borrow().stopped();
        for line in stopped {
            self.alert(line.clone());
            self.invalidate();
            // The rules' own dialogs are owned by the window.
            let front = unsafe { GetAncestor(GetForegroundWindow(), GA_ROOTOWNER) };
            if !system::in_front(self.hwnd) && front != self.hwnd {
                let words = super::toast::plain("Folder rule stopped", &line);
                self.notify_about("Folder rule stopped", &line, words, Default::default());
            }
        }
    }
    /// Give the wheels already open the workflows there are now.
    fn restock_workflows(&mut self) {
        use crate::wheel::WheelKind;
        let open = self
            .wheel
            .as_ref()
            .filter(|w| w.is_open() && w.kind() == WheelKind::Convert)
            .map(|w| w.paths().to_vec());
        if let Some(paths) = open {
            let (items, flyout) = self.offering_for(WheelKind::Convert, &paths);
            if let Some(w) = self.wheel.as_mut() {
                w.restock(items, flyout);
            }
            self.invalidate();
        }
        if self.float.is_some() {
            let available = self.available().clone();
            if let Some(fw) = self.float.as_mut() {
                fw.restock_workflows(&self.kiln, &available, &self.workflows);
            }
        }
    }

    pub(super) fn edit_workflows(&mut self, paths: Vec<PathBuf>) {
        self.workflow_editor(paths, None);
    }
    pub(super) fn workflow_editor(&mut self, paths: Vec<PathBuf>, prefill: Option<WorkflowStep>) {
        let last = paths
            .first()
            .and_then(|first| self.recent_steps.get(first))
            .cloned();
        let library = match library_dir() {
            Ok(dir) => dir,
            Err(e) => {
                self.alert(e);
                return;
            }
        };
        let (kiln, wake) = (self.kiln.clone(), self.wake.clone());
        self.workflow_state.rules.borrow_mut().listen(move || {
            wake.send(super::channel::Event::Workflows(catalog(&kiln)));
        });
        let editor = Box::new(Editor {
            prefill,
            library,
            rule_file: activity::local_dir().map(|dir| dir.join("folder-rules.toml")),
            state: self.workflow_state.clone(),
            task: None,
            kiln: self.kiln.clone(),
            settings: self.prefs.settings.clone(),
            last,
            paths: paths.clone(),
            selected: 0,
            flows: vec![],
            steps: vec![],
            next: vec![],
            choice: Choice::Close,
        });
        self.effect(Effect::Workflows {
            editor,
            palette: Box::new(self.prefs.palette),
            then: Box::new(move |app, choice| {
                refresh(&app.kiln, &app.wake);
                match choice {
                    Choice::Run(f) => app.start(Action::Workflow(f), paths, None),
                    Choice::Error(s) => app.alert(s),
                    Choice::Close => {}
                }
            }),
        });
    }
}

fn msg(h: HWND, id: i32, m: u32, w: usize, l: isize) -> isize {
    unsafe { SendDlgItemMessageW(h, id, m, WPARAM(w), LPARAM(l)).0 }
}
fn set(h: HWND, id: i32, s: &str) {
    let _ = unsafe { SetDlgItemTextW(h, id, &HSTRING::from(s)) };
}
fn get(h: HWND, id: i32) -> String {
    // Long filenames are common here. A short copy would never match.
    let len = unsafe { GetDlgItem(Some(h), id).map_or(0, |w| GetWindowTextLengthW(w)) };
    let mut buf = vec![0u16; len.max(0) as usize + 1];
    let n = unsafe { GetDlgItemTextW(h, id, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n]).trim().to_owned()
}
fn append(h: HWND, id: i32, s: &str) {
    let text = HSTRING::from(s);
    msg(
        h,
        id,
        if matches!(id, 104 | 301 | 601 | 602 | 611) {
            LB_ADDSTRING
        } else {
            CB_ADDSTRING
        },
        0,
        text.as_ptr() as isize,
    );
}
fn select(h: HWND, id: i32) -> usize {
    msg(h, id, CB_GETCURSEL, 0, 0) as usize
}
fn show(h: HWND, id: i32, visible: bool) {
    if let Ok(w) = unsafe { GetDlgItem(Some(h), id) } {
        let _ = unsafe { ShowWindow(w, if visible { SW_SHOW } else { SW_HIDE }) };
    }
}

impl Editor {
    #[cfg(test)]
    pub(super) fn input_paths(&self) -> &[PathBuf] {
        &self.paths
    }

    pub(super) fn show(self: Box<Self>, owner: HWND, palette: super::FluentPalette) -> Choice {
        let _scope = skin::Scope::enter(palette);
        let state = RefCell::new(*self);
        let result = unsafe {
            skin::scale::show(
                GetModuleHandleW(None).ok().map(Into::into),
                PCWSTR(310usize as *const u16),
                Some(owner),
                Some(dialog),
                LPARAM(&state as *const _ as isize),
            )
        };
        if result < 0 {
            return Choice::Error("Couldn't open Workflows.".into());
        }
        let mut editor = state.into_inner();
        if let Some(task) = editor.task.take() {
            task.stop();
        }
        editor.choice
    }
    fn load(&mut self, h: HWND, name: Option<&str>) -> Result<(), String> {
        let (flows, warnings) = load_library(&self.kiln, &self.library)?;
        self.flows = flows.into_iter().map(Arc::new).collect();
        msg(h, 101, CB_RESETCONTENT, 0, 0);
        append(h, 101, "New workflow");
        let mut selected = 0;
        for (i, f) in self.flows.iter().enumerate() {
            append(h, 101, &f.name);
            if Some(f.name.as_str()) == name {
                selected = i + 1;
            }
        }
        msg(h, 101, CB_SETCURSEL, selected, 0);
        self.choose(h);
        if let Some(w) = warnings.first() {
            set(h, 110, w)
        }
        Ok(())
    }
    fn load_rules(&self) -> Result<(), String> {
        let Some(path) = self.rule_file.clone() else {
            return Ok(());
        };
        let mut rules = self.state.rules.borrow_mut();
        rules.open(&self.kiln, path)?;
        rules.left_out().map_or(Ok(()), Err)
    }
    fn manage(
        &mut self,
        h: HWND,
        id: usize,
        open: impl FnOnce(HWND, &RefCell<manage::Panel<'_>>) -> Result<(), String>,
    ) -> Result<(), String> {
        if id == 121 && self.dirty(h) {
            if !self.discard(h) {
                return Ok(());
            }
            self.choose(h);
        }
        let content = if id == 121 {
            manage::Panel::Library(manage::Library::new(self))
        } else {
            manage::Panel::Folders(rules::FolderList::new(self))
        };
        let dialog = RefCell::new(content);
        open(h, &dialog)?;
        match dialog.into_inner() {
            manage::Panel::Library(lib) if lib.changed => {
                let selected = lib.selected;
                self.load(h, selected.as_deref())?;
            }
            manage::Panel::Folders(_) => {
                set(h, 110, "");
                self.state.watch_status(h, true);
            }
            _ => {}
        }
        Ok(())
    }
    fn dirty(&self, h: HWND) -> bool {
        let name = get(h, 102);
        let pinned = msg(h, 103, BM_GETCHECK, 0, 0) == 1;
        if let Some(saved) = self.selected.checked_sub(1).and_then(|i| self.flows.get(i)) {
            name != saved.name || pinned != saved.pinned || self.steps != saved.steps
        } else {
            !name.is_empty() || pinned || self.steps.as_slice() != self.prefill.as_slice()
        }
    }

    fn discard(&self, h: HWND) -> bool {
        !self.dirty(h)
            || notice::proceed(
                h,
                "Discard unsaved changes to this workflow?",
                "Discard",
                "Keep editing",
            )
    }

    fn switch(&mut self, h: HWND, allow: impl FnOnce(&Self, HWND) -> bool) {
        let proposed = select(h, 101);
        if proposed == self.selected {
            return;
        }
        // The combo has already advanced. Keep the draft and restore its
        // selection if the prompt is dismissed or the dialog cannot open.
        msg(h, 101, CB_SETCURSEL, self.selected, 0);
        if proposed <= self.flows.len() && allow(self, h) {
            msg(h, 101, CB_SETCURSEL, proposed, 0);
            self.choose(h);
        }
    }

    fn choose(&mut self, h: HWND) {
        self.selected = select(h, 101);
        let selected = self.selected.checked_sub(1).and_then(|i| self.flows.get(i));
        self.steps = selected
            .map(|f| f.steps.clone())
            .unwrap_or_else(|| self.prefill.iter().cloned().collect());
        set(h, 102, selected.map_or("", |f| &f.name));
        msg(
            h,
            103,
            BM_SETCHECK,
            usize::from(selected.is_some_and(|f| f.pinned)),
            0,
        );
        self.refresh(h);
    }
    fn current(&self) -> PathBuf {
        let mut p = self.paths.first().cloned().unwrap_or_default();
        for step in &self.steps {
            p = step.next_path(&self.kiln, &p);
        }
        p
    }
    fn refresh(&mut self, h: HWND) {
        msg(h, 104, LB_RESETCONTENT, 0, 0);
        for (i, s) in self.steps.iter().enumerate() {
            append(h, 104, &format!("{}. {}", i + 1, s.label()));
        }
        if let Some(i) = self.steps.len().checked_sub(1) {
            msg(h, 104, LB_SETCURSEL, i, 0);
        }
        self.step_buttons(h);
        let p = self.current();
        self.next.clear();
        msg(h, 106, CB_RESETCONTENT, 0, 0);
        if let Some(s) = self.last.as_ref().filter(|_| self.steps.is_empty()) {
            append(h, 106, &format!("Last settings · {}", s.label()));
            self.next.push(Next::Last(Box::new(s.clone())));
        }
        for t in self.kiln.targets_for(&p) {
            append(h, 106, &format!("Convert to {}", t.code()));
            self.next.push(Next::Convert(t.ext.clone()));
        }
        if let Some(f) = self.kiln.registry().format_of(&p) {
            for t in self
                .kiln
                .tools_for(&[&p])
                .into_iter()
                .filter(|t| *t != Tool::Merge)
            {
                append(h, 106, t.label(f.kind));
                self.next.push(Next::Tool(t));
            }
        }
        msg(h, 106, CB_SETCURSEL, 0, 0);
        self.argument(h);
        set(h, 110, "");
    }
    fn argument(&self, h: HWND) {
        let (label, value) = match self.next.get(select(h, 106)) {
            Some(Next::Tool(Tool::Resize)) => ("Longest side in &pixels", "1600"),
            Some(Next::Tool(Tool::Smaller)) => ("&Max size per file in MB", "10"),
            _ => ("", ""),
        };
        set(h, 108, label);
        set(h, 109, value);
        show(h, 109, !label.is_empty());
    }
    fn step_buttons(&self, h: HWND) {
        let i = msg(h, 104, LB_GETCURSEL, 0, 0) as usize;
        let selected = i < self.steps.len();
        if !selected {
            transfer_focus(h, 105, 106);
        }
        if !selected || i == 0 {
            transfer_focus(h, 122, 104);
        }
        if !selected || i + 1 >= self.steps.len() {
            transfer_focus(h, 123, 104);
        }
        enable(h, 105, selected);
        enable(h, 122, selected && i > 0);
        enable(h, 123, selected && i + 1 < self.steps.len());
    }
    fn move_step(&mut self, h: HWND, delta: isize) -> Result<(), String> {
        let from = msg(h, 104, LB_GETCURSEL, 0, 0) as usize;
        let Some(to) = from.checked_add_signed(delta) else {
            return Ok(());
        };
        let mut draft = Workflow::new("Draft".into(), self.steps.clone(), false);
        let first = self.paths.first().filter(|p| draft.accepts(&self.kiln, p));
        draft.move_step(&self.kiln, from, to)?;
        if first.is_some_and(|p| !draft.accepts(&self.kiln, p)) {
            return Err("That order won't work with the selected file.".into());
        }
        self.steps = draft.steps;
        self.refresh(h);
        msg(h, 104, LB_SETCURSEL, to, 0);
        self.step_buttons(h);
        Ok(())
    }
    fn add(&mut self, h: HWND) -> Result<(), String> {
        if self.steps.len() >= 8 {
            return Err("A workflow holds up to eight steps.".into());
        }
        let step = match self.next.get(select(h, 106)).ok_or("Choose a step.")? {
            Next::Last(s) => s.as_ref().clone(),
            Next::Convert(ext) => {
                let r = self.kiln.registry();
                let from = r
                    .format_of(&self.current())
                    .ok_or("Choose a supported file.")?;
                WorkflowStep::convert(
                    ext,
                    &self
                        .settings
                        .options_for(from, r.format(ext).ok_or("Choose a format.")?),
                )
            }
            Next::Tool(t) => {
                let mut opts = self.settings.options();
                if *t == Tool::Resize {
                    opts.tool.long_side = Some(
                        get(h, 109)
                            .parse()
                            .map_err(|_| "Enter the longest side in pixels.")?,
                    )
                }
                if *t == Tool::Smaller {
                    opts.tool.max_bytes = Some(megabytes(&get(h, 109))?)
                }
                WorkflowStep::tool(*t, &opts)
            }
        };
        let mut test = Workflow::new("Test".into(), self.steps.clone(), false);
        test.steps.push(step);
        test.validate(&self.kiln)?;
        self.steps = test.steps;
        self.refresh(h);
        Ok(())
    }
    fn draft(&self, h: HWND) -> Result<Workflow, String> {
        let flow = Workflow::new(
            get(h, 102),
            self.steps.clone(),
            msg(h, 103, BM_GETCHECK, 0, 0) == 1,
        );
        flow.validate(&self.kiln)?;
        Ok(flow)
    }
    fn store(&mut self, h: HWND) -> Result<bool, String> {
        let flow = self.draft(h)?;
        if let Some(prior) = self
            .selected
            .checked_sub(1)
            .and_then(|i| self.flows.get(i))
            .filter(|f| f.name == flow.name)
        {
            if **prior != flow
                && !confirm(
                    h,
                    &format!(
                        "Update {}? Kiln will keep a backup of the current workflow.",
                        flow.name
                    ),
                )
            {
                return Ok(false);
            }
            flow.revise(&self.kiln, &self.library, prior)?;
        } else {
            flow.save(&self.kiln, &self.library)?;
        }
        self.load(h, Some(&flow.name))?;
        set(h, 110, "Saved.");
        Ok(true)
    }
    fn command(&mut self, h: HWND, id: usize, code: usize) -> Result<(), String> {
        if let Some(task) = &self.task {
            if id == 2 {
                task.cancel.cancel();
                set(h, 110, "Stopping…");
            }
            return Ok(());
        }
        match id {
            101 if code == CBN_SELCHANGE as usize => self.switch(h, Self::discard),
            106 if code == CBN_SELCHANGE as usize => self.argument(h),
            104 if code == LBN_SELCHANGE as usize => self.step_buttons(h),
            122 => self.move_step(h, -1)?,
            123 => self.move_step(h, 1)?,
            105 => {
                let i = msg(h, 104, LB_GETCURSEL, 0, 0) as usize;
                if i < self.steps.len() {
                    self.steps.remove(i);
                    self.refresh(h);
                    if !self.steps.is_empty() {
                        msg(h, 104, LB_SETCURSEL, i.min(self.steps.len() - 1), 0);
                        self.step_buttons(h);
                    }
                }
            }
            107 => self.add(h)?,
            112 | 113 | 114 | 118 => self.process(h, id)?,
            119 => self.results(h)?,
            120 | 121 => self.manage(h, id, manage::open)?,
            111 => {
                self.store(h)?;
            }
            1 if self.prefill.is_some() => {
                if self.store(h)? {
                    let _ = unsafe { EndDialog(h, 1) };
                }
            }
            1 => {
                if self.paths.is_empty() {
                    return Err("Select files to run this workflow.".into());
                }
                let f = self.draft(h)?;
                if !self.paths.iter().all(|p| f.accepts(&self.kiln, p)) {
                    return Err("Choose files that support every step.".into());
                }
                if self.dirty(h)
                    && !notice::proceed(
                        h,
                        "Run once without saving these changes?",
                        "Run once",
                        "Keep editing",
                    )
                {
                    return Ok(());
                }
                self.choice = Choice::Run(Arc::new(f));
                let _ = unsafe { EndDialog(h, 1) };
            }
            2 if self.discard(h) => {
                let _ = unsafe { EndDialog(h, 0) };
            }
            _ => {}
        }
        Ok(())
    }
}
// Keep Tab/Enter on an enabled control when the focused action reaches
// a boundary (for example moving the first step up).
fn transfer_focus(h: HWND, from: i32, to: i32) {
    unsafe {
        let (Ok(old), Ok(next)) = (GetDlgItem(Some(h), from), GetDlgItem(Some(h), to)) else {
            return;
        };
        if windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() == old {
            SendMessageW(
                h,
                WM_NEXTDLGCTL,
                Some(WPARAM(next.0 as usize)),
                Some(LPARAM(1)),
            );
        }
    }
}
fn enable(h: HWND, id: i32, on: bool) {
    if let Ok(c) = unsafe { GetDlgItem(Some(h), id) } {
        let _ = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(c, on) };
    }
}
use notice::confirm;
impl Editor {
    fn start_task(
        &mut self,
        h: HWND,
        work: impl FnOnce(&CancelToken, Meter) -> Result<Output, String> + Send + 'static,
    ) -> Result<(), String> {
        let cancel = CancelToken::new();
        let token = cancel.clone();
        let meter = Meter::default();
        let progress = meter.clone();
        let worker = kiln_core::spawn_worker("Kiln workflow", move || work(&token, progress))
            .map_err(|e| e.to_string())?;
        self.task = Some(Task {
            cancel,
            worker,
            meter,
        });
        for id in (101..=123).filter(|&id| id != 110) {
            transfer_focus(h, id, 2);
            enable(h, id, false)
        }
        enable(h, 1, false);
        set(h, 2, "Cancel");
        set(h, 110, "Preparing…");
        if unsafe { SetTimer(Some(h), 42, 150, None) } == 0 {
            if let Some(t) = self.task.take() {
                t.cancel.cancel();
            }
            self.idle(h);
            return Err("Couldn't start the progress timer.".into());
        }
        Ok(())
    }
    fn idle(&self, h: HWND) {
        let _ = unsafe { KillTimer(Some(h), 42) };
        for id in 101..=123 {
            enable(h, id, true)
        }
        enable(h, 1, true);
        if self.paths.is_empty() {
            for id in [1, 107, 112, 113, 114, 118] {
                enable(h, id, false)
            }
        }
        self.step_buttons(h);
        set(h, 2, "Close");
    }
    fn poll(&mut self, h: HWND) -> Result<(), String> {
        let Some(task) = &self.task else {
            return Ok(());
        };
        if !task.worker.is_finished() {
            if !task.cancel.is_cancelled() {
                if let Some(label) = task.meter.line() {
                    if get(h, 110) != label {
                        set(h, 110, &label);
                    }
                }
            }
            return Ok(());
        }
        self.idle(h);
        let Some(task) = self.task.take() else {
            return Ok(());
        };
        set(h, 110, "");
        match task
            .worker
            .join()
            .map_err(|_| "The workflow stopped unexpectedly.")??
        {
            Output::Results(record) => {
                set(h, 110, &record.label());
                self.present(h, vec![record])?;
            }
            Output::History(items) => self.present(h, items)?,
        }
        Ok(())
    }
    fn export(&self, h: HWND, flow: Workflow, dir: PathBuf) -> Result<Export, String> {
        let mut opts = self.settings.options();
        opts.out_dir = Some(dir);
        let history = if msg(h, 116, BM_GETCHECK, 0, 0) == 1 {
            Some(activity::history_dir().ok_or("Can't find the local history folder.")?)
        } else {
            None
        };
        Ok(Export {
            kiln: self.kiln.clone(),
            book: self.state.book.clone(),
            opts,
            flow,
            history,
            meter: Meter::default(),
            tree: msg(h, 115, BM_GETCHECK, 0, 0) == 1,
        })
    }
    fn process(&mut self, h: HWND, id: usize) -> Result<(), String> {
        let paths = self.paths.clone();
        let first = paths.first().ok_or("Choose files first.")?.clone();
        let kiln = self.kiln.clone();
        let mut opts = self.settings.options();
        if id == 118 {
            let max = megabytes(&get(h, 117))?;
            let Some(dir) = system::pick_folder(h, "Save the files that fit the total size") else {
                return Ok(());
            };
            opts.out_dir = Some(dir);
            let book = self.state.book.clone();
            return self.start_task(h, move |cancel, meter| {
                book.fit(&kiln, &paths, max, &opts, &meter, cancel)
                    .map(Output::Results)
            });
        }
        let flow = self.draft(h)?;
        if id == 112 {
            return compare::Browser::new(kiln, flow, paths, opts).show(h);
        }
        if id == 113 {
            if !flow.accepts(&kiln, &first) {
                return Err("Choose a workflow for the first file.".into());
            }
            let ext = first
                .extension()
                .and_then(|x| x.to_str())
                .ok_or("Choose a file with an extension.")?
                .to_owned();
            let Some(folder) = system::pick_folder(h, "Watch for new files") else {
                return Ok(());
            };
            let Some(dir) = system::pick_folder(h, "Save new results in a separate folder") else {
                return Ok(());
            };
            let rule = self.export(h, flow, dir.clone())?;
            let question = format!(
                "Run {} on new {} files in {} until Kiln closes?\n\nSave copies in {}. Existing files are skipped.",
                rule.flow.name,
                ext.to_uppercase(),
                folder.display(),
                dir.display()
            );
            if !confirm(h, &question) {
                return Ok(());
            }
            self.state.rules.borrow_mut().start(folder, ext, rule)?;
            self.state.watch_status(h, true);
            return Ok(());
        }
        let Some(dir) = system::pick_folder(h, "Save workflow results") else {
            return Ok(());
        };
        let mut job = self.export(h, flow, dir)?;
        self.start_task(h, move |cancel, meter| {
            job.meter = meter;
            job.run(&paths, cancel).map(Output::Results)
        })
    }
    fn results(&mut self, h: HWND) -> Result<(), String> {
        let book = self.state.book.clone();
        let kiln = self.kiln.clone();
        self.start_task(h, move |cancel, _| {
            let mut list = book.list();
            if let Some(root) = activity::history_dir() {
                for r in activity::past(&root, &kiln, cancel) {
                    if !list.iter().any(|x| x.journal == r.journal) {
                        list.push(r)
                    }
                }
            }
            if cancel.is_cancelled() {
                return Err("Cancelled.".into());
            }
            Ok(Output::History(list))
        })
    }
    fn present(&mut self, h: HWND, list: Vec<Record>) -> Result<(), String> {
        if list.is_empty() {
            return Err("No saved batches yet.".into());
        }
        if let Some(r) = results::choose(h, list)? {
            if r.fit_limit.is_some() {
                let kiln = self.kiln.clone();
                let book = self.state.book.clone();
                let opts = self.settings.options();
                return self.start_task(h, move |cancel, meter| {
                    book.finish_fit(&kiln, r, &opts, &meter, cancel)
                        .map(Output::Results)
                });
            }
            let Some(flow) = r.flow.clone() else {
                return Ok(());
            };
            let mut job = self.export(h, flow, r.dir.clone())?;
            self.start_task(h, move |cancel, meter| {
                job.meter = meter;
                job.retry(&r, cancel).map(Output::Results)
            })?;
        }
        Ok(())
    }
}
fn megabytes(s: &str) -> Result<u64, String> {
    s.parse::<f64>()
        .ok()
        .filter(|n| (0.000001..=1_000_000.).contains(n))
        .map(|n| (n * 1_000_000.).round() as u64)
        .ok_or("Enter a size in MB.".into())
}

// The caller owns the cell until the dialog closes. A control can
// synchronously notify us during an update, so never reborrow mutably.
unsafe extern "system" fn dialog(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> isize {
    if let Some(v) = skin::message(h, m, w, l) {
        return v;
    }
    if m == WM_INITDIALOG {
        skin::init(h);
    }
    if !matches!(m, WM_INITDIALOG | WM_COMMAND | WM_CLOSE | WM_TIMER) {
        return 0;
    }
    if m == WM_INITDIALOG {
        SetWindowLongPtrW(h, GWLP_USERDATA, l.0);
    }
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const RefCell<Editor>;
    let Some(cell) = ptr.as_ref() else { return 0 };
    let Ok(mut editor) = cell.try_borrow_mut() else {
        return 0;
    };
    let reply = match m {
        WM_INITDIALOG => {
            set(h, 117, "20");
            let r = editor.load(h, None).and_then(|_| editor.load_rules());
            editor.state.watch_status(h, true);
            if editor.prefill.is_some() {
                set(h, 1, "Save");
                show(h, 111, false);
            }
            if editor.paths.is_empty() {
                for id in [1, 107, 112, 113, 114, 118] {
                    enable(h, id, false)
                }
            }
            r
        }
        WM_TIMER if w.0 == WATCH_STATUS => {
            if editor.task.is_none() {
                editor.state.watch_status(h, false);
            }
            Ok(())
        }
        WM_TIMER if w.0 == 42 => editor.poll(h),
        WM_TIMER => return 0,
        WM_CLOSE => editor.command(h, 2, 0),
        _ => editor.command(h, w.0 & 0xffff, w.0 >> 16),
    };
    if let Err(s) = reply {
        set(h, 110, &s);
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{JobState, Saved};
    use std::time::{Duration, Instant};

    const IMAGE: &[u8] = include_bytes!("../../../../tests/fixtures/photo.png");

    struct Batch {
        state: State,
        paths: Vec<PathBuf>,
        action: Action,
    }
    impl Batch {
        /// One tracked job for each folder's `photo.png`, numbered in order.
        fn new(root: &Path, folders: &[&str]) -> Self {
            let paths: Vec<_> = folders
                .iter()
                .map(|name| {
                    let dir = root.join(name);
                    std::fs::create_dir(&dir).unwrap();
                    let path = dir.join("photo.png");
                    std::fs::write(&path, IMAGE).unwrap();
                    path
                })
                .collect();
            let step = WorkflowStep::convert("jpg", &Default::default());
            let flow = Arc::new(Workflow::new("Copies".into(), vec![step], false));
            let action = Action::Workflow(flow.clone());
            let sources = App::workflow_sources(&action, &paths).unwrap();
            for (i, path) in paths.iter().enumerate() {
                sources.before(i, path.clone())();
            }
            let state = State::default();
            state.pending.borrow_mut().push(Pending {
                flow,
                sources,
                files: paths
                    .iter()
                    .enumerate()
                    .map(|(i, path)| Tracked {
                        job: JobId(i as u64),
                        path: path.clone(),
                        dest: path.parent().unwrap().to_owned(),
                        outcome: Outcome::Working,
                    })
                    .collect(),
            });
            Self {
                state,
                paths,
                action,
            }
        }
        fn done(&self, outputs: Vec<PathBuf>, saved: Option<PathBuf>) -> JobState {
            JobState::Done {
                action: self.action.clone(),
                outputs,
                saved: saved.map(Saved::Folder),
            }
        }
        fn settle(&self, running: &[u64], saving: &HashSet<PathBuf>) {
            self.state.settle(
                |id| running.contains(&id.0),
                |_, path| saving.contains(path),
                |p| self.paths.iter().any(|x| x == p),
            );
        }
        fn record(&self) -> Record {
            let until = Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(r) = self.state.book.list().into_iter().next() {
                    return r;
                }
                assert!(Instant::now() < until, "the batch wasn't recorded");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
    fn result(path: &Path) -> (PathBuf, Stamps) {
        std::fs::write(path, b"result").unwrap();
        let stamp = Stamp::read(path).unwrap();
        (path.to_owned(), HashMap::from([(path.to_owned(), stamp)]))
    }

    #[test]
    fn a_retry_after_a_mixed_run_saves_beside_each_input() {
        let d = tempfile::tempdir().unwrap();
        let b = Batch::new(d.path(), &["a", "b"]);
        let (a_out, stamps) = result(&d.path().join("a/photo.jpg"));
        let done = b.done(vec![a_out.clone()], Some(d.path().join("a")));
        b.state.job_ended(JobId(0), &done, &stamps);
        b.state.job_ended(JobId(1), &JobState::Cancelled, &stamps);
        b.settle(&[], &HashSet::new());
        let record = b.record();
        assert_eq!(record.outputs(), [a_out]);
        assert_eq!(record.retry(), b.paths[1..]);
        assert_eq!(record.folders(true), [d.path().join("b")]);
        let export = Export {
            kiln: Arc::new(Kiln::new()),
            book: b.state.book.clone(),
            flow: record.flow.clone().unwrap(),
            opts: kiln_core::Options {
                out_dir: Some(record.dir.clone()),
                ..Default::default()
            },
            tree: true,
            history: None,
            meter: Meter::default(),
        };
        let after = export.retry(&record, &CancelToken::new()).unwrap();
        assert!(after.retry().is_empty());
        assert!(d.path().join("b/photo.jpg").is_file());
        assert_eq!(std::fs::read_dir(d.path().join("a")).unwrap().count(), 2);
        assert_eq!(b.state.book.list().len(), 1);
    }

    #[test]
    fn a_cancelled_queued_job_waits_for_its_original_reader_off_the_ui_thread() {
        let d = tempfile::tempdir().unwrap();
        let b = Batch::new(d.path(), &["a"]);
        let (tx, rx) = std::sync::mpsc::channel();
        let slots: Slots = Arc::new([Default::default()]);
        let eager = slots.clone();
        let path = b.paths[0].clone();
        let reader = std::thread::spawn(move || {
            rx.recv_timeout(Duration::from_secs(5)).unwrap();
            Sources::capture(&eager, 0, &path);
        });
        b.state.pending.borrow_mut()[0].sources = Sources {
            slots,
            reader: Some(reader),
        };
        b.state
            .job_ended(JobId(0), &JobState::Cancelled, &Stamps::new());
        b.settle(&[], &HashSet::new());
        assert!(b.state.book.list().is_empty());
        tx.send(()).unwrap();
        assert_eq!(b.record().retry(), b.paths);
    }

    #[test]
    fn a_reused_held_filename_belongs_to_its_own_export() {
        let d = tempfile::tempdir().unwrap();
        let b = Batch::new(d.path(), &["a"]);
        let second = Batch::new(d.path(), &["b"]);
        let held = d.path().join("held.jpg");
        let done = b.done(vec![held.clone()], None);
        b.state.job_ended(JobId(0), &done, &Stamps::new());
        b.state.saving(10, std::slice::from_ref(&held));
        let mut next = second.state.pending.borrow_mut().pop().unwrap();
        next.files[0].job = JobId(1);
        b.state.pending.borrow_mut().push(next);
        b.state.job_ended(JobId(1), &done, &Stamps::new());
        b.state.saving(11, std::slice::from_ref(&held));
        for (id, folder) in [(10, "a"), (11, "b")] {
            let (path, stamps) = result(&d.path().join(folder).join("photo.jpg"));
            b.state
                .saved(id, &[(held.clone(), Some(path.clone()))], &stamps);
            b.settle(&[99], &HashSet::new());
            assert_eq!(b.record().outputs(), [path]);
            assert_eq!(b.record().dir, d.path().join(folder));
        }
        assert_eq!(b.state.book.list().len(), 2);
    }

    #[test]
    fn clearing_an_unfinished_batch_keeps_its_completed_rows() {
        let d = tempfile::tempdir().unwrap();
        let b = Batch::new(d.path(), &["a", "b", "c"]);
        let (path, stamps) = result(&d.path().join("a/photo.jpg"));
        b.state.job_ended(
            JobId(0),
            &b.done(vec![path.clone()], Some(d.path().join("a"))),
            &stamps,
        );
        b.state.job_ended(JobId(1), &JobState::Cancelled, &stamps);
        b.settle(&[2], &HashSet::new());
        assert!(b.state.book.list().is_empty());
        b.state.settle(|_| false, |_, _| false, |_| false);
        assert_eq!(b.record().outputs(), [path]);
        assert_eq!(b.record().retry(), b.paths[1..2]);
        assert!(b.state.pending.borrow().is_empty());
    }

    #[test]
    fn a_fast_job_captures_its_source_before_a_late_reader() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("photo.png");
        std::fs::write(&path, IMAGE).unwrap();
        let sources = Sources {
            slots: Arc::new([Default::default()]),
            reader: None,
        };
        sources.before(0, path.clone())();
        std::fs::rename(&path, d.path().join("first.png")).unwrap();
        std::fs::write(&path, IMAGE).unwrap();
        Sources::capture(&sources.slots, 0, &path);
        assert!(!sources.slots[0].get().unwrap().matches());
    }

    #[test]
    fn an_input_replaced_before_the_batch_ends_is_not_retried() {
        let d = tempfile::tempdir().unwrap();
        let b = Batch::new(d.path(), &["a", "b"]);
        let none = Stamps::new();
        b.state.job_ended(JobId(0), &JobState::Cancelled, &none);
        std::fs::rename(&b.paths[0], d.path().join("original.png")).unwrap();
        std::fs::write(&b.paths[0], IMAGE).unwrap();
        b.state.job_ended(JobId(1), &JobState::Cancelled, &none);
        b.settle(&[], &HashSet::new());
        assert_eq!(b.record().retry(), b.paths[1..]);
    }

    #[test]
    fn a_later_job_on_a_row_does_not_change_the_earlier_batch() {
        let d = tempfile::tempdir().unwrap();
        let b = Batch::new(d.path(), &["a", "b"]);
        let held = d.path().join("held.jpg");
        b.state
            .job_ended(JobId(0), &b.done(vec![held.clone()], None), &Stamps::new());
        let saving = HashSet::from([held.clone()]);
        b.settle(&[], &saving);
        assert_eq!(b.state.pending.borrow().len(), 1, "a save is under way");
        let (saved, stamps) = result(&d.path().join("a/photo.jpg"));
        b.state.saving(4, std::slice::from_ref(&held));
        b.state.saved(4, &[(held, Some(saved.clone()))], &stamps);
        // The first row runs again, and fails, while the second still works.
        let later = JobState::Cancelled;
        b.state.job_ended(JobId(7), &later, &stamps);
        b.settle(&[1], &HashSet::new());
        assert_eq!(b.state.pending.borrow().len(), 1, "a job is running");
        b.state.job_ended(JobId(1), &later, &stamps);
        b.settle(&[], &HashSet::new());
        let record = b.record();
        assert_eq!(record.outputs(), [saved]);
        assert_eq!(record.retry(), b.paths[1..]);
    }

    #[test]
    fn a_saved_result_without_an_identity_is_kept_and_never_retried() {
        let d = tempfile::tempdir().unwrap();
        let b = Batch::new(d.path(), &["a"]);
        let (saved, _) = result(&d.path().join("a/photo.jpg"));
        let done = b.done(vec![saved.clone()], Some(d.path().join("a")));
        b.state.job_ended(JobId(0), &done, &Stamps::new());
        b.settle(&[], &HashSet::new());
        let record = b.record();
        assert_eq!(record.rows[0].outputs[0].path, saved);
        assert!(record.has_unverified());
        assert!(record.retry().is_empty() && record.outputs().is_empty());
    }

    #[test]
    fn long_progress_text_reads_back_whole() {
        use windows::core::w;
        let long = format!("50%   ·   1 of 2 processed   ·   {}.png", "n".repeat(400));
        unsafe {
            // Neither window is ever shown.
            let make = |parent, style, id: usize| {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!(""),
                    style,
                    0,
                    0,
                    10,
                    10,
                    parent,
                    (id != 0).then_some(HMENU(id as *mut _)),
                    None,
                    None,
                )
                .unwrap()
            };
            let parent = make(None, WS_POPUP, 0);
            let _child = make(Some(parent), WS_CHILD, 110);
            set(parent, 110, &long);
            assert_eq!(get(parent, 110), long);
            DestroyWindow(parent).unwrap();
        }
    }
}
