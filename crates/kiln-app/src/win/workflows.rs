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
use activity::{Book, Export, Record, Watch};
use kiln_core::CancelToken;
use std::rc::Rc;

#[derive(Clone, Default)]
pub(super) struct State {
    book: Book,

    pending: Vec<(Arc<Workflow>, Vec<PathBuf>)>,
    rules: Rc<RefCell<rules::Rules>>,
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
const WATCH_STATUS: usize = 43;
impl State {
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
use std::{cell::RefCell, path::PathBuf, sync::Arc};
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
        use crate::model::JobState;
        let pending = std::mem::take(&mut self.workflow_state.pending);
        for (flow, paths) in pending {
            if paths
                .iter()
                .filter_map(|p| self.files.index_of(p))
                .any(|i| self.row_saving(i))
            {
                self.workflow_state.pending.push((flow, paths));
                continue;
            }
            let finished = paths
                .into_iter()
                .filter_map(|p| {
                    let i = self.files.index_of(&p)?;
                    let e = &self.files.entries()[i];
                    match &e.job {
                        JobState::Done {
                            action: Action::Workflow(f),
                            ..
                        } if f == &flow => {
                            let saved = self.recyclable(i);
                            if saved.is_empty() {
                                return None;
                            }
                            let stamps = saved
                                .iter()
                                .filter_map(|path| self.work.results.get(path).cloned())
                                .collect();
                            Some((p, stamps, None))
                        }
                        JobState::Failed { message, .. } => {
                            Some((p, vec![], Some(message.clone())))
                        }
                        JobState::Cancelled => Some((p, vec![], Some("Cancelled".into()))),
                        _ => None,
                    }
                })
                .collect();
            self.workflow_state.book.remember(flow, finished);
        }
    }
    pub(super) fn track_workflow(&mut self, action: &Action, paths: &[PathBuf]) {
        if let Action::Workflow(flow) = action {
            self.workflow_state
                .pending
                .push((flow.clone(), paths.to_vec()));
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
    let mut buf = [0u16; 256];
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
        state.into_inner().choice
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
        self.state.rules.borrow_mut().open(&self.kiln, path)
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
