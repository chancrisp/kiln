//! The owned Kiln file, folder and program chooser. Native edits and
//! list boxes retain keyboard navigation, selection and UI Automation.
mod browse;
use super::*;
pub(in crate::win) use browse::Mode;
use browse::{Answer, Entry, Job, Place, Reply};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::Path};
use windows::Win32::UI::{
    Controls::{EM_SETLIMITTEXT, EM_SETSEL},
    Input::KeyboardAndMouse::GetFocus,
};

const LOCATION: i32 = 501;
const BACK: i32 = 502;
const UP: i32 = 503;
const GO: i32 = 504;
const PLACES: i32 = 505;
const MULTI: i32 = 506;
const SINGLE: i32 = 507;
const FILTER: i32 = 508;
const STATUS: i32 = 509;
const WINDOWS: i32 = 510;
const HEADING: i32 = 511;
const NEW_FOLDER: i32 = 512;
const NAME: i32 = 513;
const ALL_FILES: i32 = 514;
const TIMER: usize = 57;

pub(in crate::win) fn open(
    owner: HWND,
    title: &str,
    mode: Mode,
    start: Option<&Path>,
    catalog: Option<Arc<Kiln>>,
) -> Vec<PathBuf> {
    let _modal = system::Modal::open();
    let state = RefCell::new(Picker::new(title, mode, start.map(Path::to_owned), catalog));
    let result = unsafe {
        skin::scale::show(
            GetModuleHandleW(None).ok().map(Into::into),
            PCWSTR(314usize as *const u16),
            Some(owner),
            Some(dialog),
            LPARAM(&state as *const _ as isize),
        )
    };
    match result {
        1 => std::mem::take(&mut state.borrow_mut().result),
        -1 => system::browse_windows(owner, title, mode, start).unwrap_or_default(),
        _ => Vec::new(),
    }
}

struct Pending {
    worker: std::thread::JoinHandle<Answer>,
    cancel: CancelToken,
    back: bool,
    focus: i32,
}
pub(super) struct Picker {
    title: String,
    catalog: Option<Arc<Kiln>>,
    mode: Mode,
    start: Option<PathBuf>,
    current: Option<PathBuf>,
    history: Vec<PathBuf>,
    places: Vec<Place>,
    rows: Vec<Entry>,
    visible: Vec<usize>,
    cursor: usize,
    query: String,
    dirty: bool,
    task: Option<Pending>,
    result: Vec<PathBuf>,
}

fn field_text(h: HWND, id: i32) -> OsString {
    unsafe {
        let Ok(control) = GetDlgItem(Some(h), id) else {
            return OsString::new();
        };
        let len = GetWindowTextLengthW(control).max(0) as usize;
        let mut text = vec![0; len + 1];
        let n = GetWindowTextW(control, &mut text) as usize;
        OsString::from_wide(&text[..n])
    }
}
fn focus_id(h: HWND) -> i32 {
    unsafe {
        let c = GetFocus();
        if GetParent(c).ok() == Some(h) {
            GetDlgCtrlID(c)
        } else {
            0
        }
    }
}
fn focus_control(h: HWND, id: i32) {
    unsafe {
        if let Ok(c) = GetDlgItem(Some(h), id) {
            SendMessageW(
                h,
                WM_NEXTDLGCTL,
                Some(WPARAM(c.0 as usize)),
                Some(LPARAM(1)),
            );
        }
    }
}

fn insert(h: HWND, id: i32, label: &str) -> isize {
    let text = HSTRING::from(label);
    msg(h, id, LB_ADDSTRING, 0, text.as_ptr() as isize)
}

impl Picker {
    pub(super) fn new(
        title: &str,
        mode: Mode,
        start: Option<PathBuf>,
        catalog: Option<Arc<Kiln>>,
    ) -> Self {
        Self {
            title: title.into(),
            catalog,
            mode,
            start,
            current: None,
            history: vec![],
            places: vec![],
            rows: vec![],
            visible: vec![],
            cursor: 0,
            query: String::new(),
            dirty: false,
            task: None,
            result: vec![],
        }
    }
    fn list(&self) -> i32 {
        if self.mode == Mode::Files {
            MULTI
        } else {
            SINGLE
        }
    }
    fn init(&mut self, h: HWND) {
        set(h, 401, &self.title);
        skin::init(h);
        let (heading, action) = match self.mode {
            Mode::Files => ("F&iles", "&Open"),
            Mode::Folder => ("Fol&ders", "&Choose folder"),
            Mode::Program => ("Progra&ms (.exe)", "&Open"),
        };
        set(h, HEADING, heading);
        set(h, 1, action);
        show(h, MULTI, self.list() == MULTI);
        show(h, SINGLE, self.list() == SINGLE);
        show(h, NEW_FOLDER, self.mode == Mode::Folder);
        msg(h, LOCATION, EM_SETLIMITTEXT, 32767, 0);
        for id in [
            LOCATION,
            BACK,
            UP,
            GO,
            PLACES,
            self.list(),
            FILTER,
            WINDOWS,
            NEW_FOLDER,
            1,
            2,
        ] {
            unsafe {
                if let Ok(c) = GetDlgItem(Some(h), id) {
                    let _ =
                        windows::Win32::UI::Shell::SetWindowSubclass(c, Some(keys), 4, id as usize);
                }
            }
        }
        if self.mode == Mode::Files {
            unsafe {
                multiple(h, true);
            }
        }
        self.begin(h, Job::Places, false);
    }
    fn add_place(&mut self, h: HWND, link: Place) {
        let i = insert(h, PLACES, &link.name);
        if i >= 0 {
            msg(h, PLACES, LB_SETITEMDATA, i as usize, link.glyph as isize);
            self.places.push(link);
        }
    }
    #[cfg(test)]
    pub(super) fn sample_places(&mut self, h: HWND, root: &Path) {
        for (name, _, glyph) in browse::SHORTCUTS {
            let path = root.join(name);
            std::fs::create_dir_all(&path).unwrap();
            self.add_place(
                h,
                Place {
                    name: name.into(),
                    path,
                    glyph,
                },
            );
        }
    }
    fn controls(&self, h: HWND) {
        let idle = self.task.is_none();
        let loaded = idle && self.current.is_some();
        enable(h, BACK, idle && !self.history.is_empty());
        enable(
            h,
            UP,
            idle && self.current.as_ref().is_some_and(|p| p.parent().is_some()),
        );
        for id in [GO, LOCATION, PLACES] {
            enable(h, id, idle);
        }
        for id in [FILTER, self.list()] {
            enable(h, id, loaded);
        }
        enable(h, NEW_FOLDER, loaded && !self.dirty);
        enable(h, 1, idle && (self.dirty || loaded));
    }
    fn begin(&mut self, h: HWND, job: Job, back: bool) {
        if self.task.is_some() {
            return;
        }
        let mode = self.mode;
        let cancel = CancelToken::new();
        let token = cancel.clone();
        let Ok(worker) = kiln_core::spawn_worker("Kiln picker", move || job.run(mode, &token))
        else {
            self.controls(h);
            set(h, STATUS, "Can’t start the picker. Try Browse in Windows.");
            return;
        };
        self.task = Some(Pending {
            worker,
            cancel,
            back,
            focus: focus_id(h),
        });
        self.controls(h);
        set(h, STATUS, "Loading…");
        self.tick(h);
    }
    fn tick(&mut self, h: HWND) {
        if unsafe { SetTimer(Some(h), TIMER, 20, None) } == 0 {
            if let Some(p) = self.task.take() {
                p.cancel.cancel();
            }
            self.controls(h);
            set(
                h,
                STATUS,
                "Can’t display the folder. Try Browse in Windows.",
            );
        }
    }
    fn poll(&mut self, h: HWND) {
        let Some(pending) = self.task.as_ref() else {
            self.populate(h);
            return;
        };
        if !pending.worker.is_finished() {
            return;
        }
        let Some(pending) = self.task.take() else {
            return;
        };
        let _ = unsafe { KillTimer(Some(h), TIMER) };
        let answer = pending
            .worker
            .join()
            .unwrap_or(Err("Can’t read this location. Try Browse in Windows."));
        let mut focus = pending.focus;
        match answer {
            Ok(Reply::Places(links)) => {
                for link in links {
                    self.add_place(h, link);
                }
                let first = self.start.take().filter(|p| p.is_absolute()).or_else(|| {
                    self.places
                        .iter()
                        .find(|p| p.name == "Documents")
                        .or(self.places.first())
                        .map(|p| p.path.clone())
                });
                if let Some(path) = first {
                    self.begin(h, Job::Visit(path), false);
                    return;
                }
                self.controls(h);
                set(h, STATUS, "Enter a location or browse in Windows.");
                focus = LOCATION;
            }
            Ok(Reply::Listing(path, rows)) => {
                if pending.back {
                    self.history.pop();
                }
                if let Some(previous) = self.current.replace(path.clone()) {
                    if !pending.back && previous != path {
                        self.history.push(previous);
                    }
                }
                self.set_location(h, &path);
                self.rows = rows;
                set(h, FILTER, "");
                self.controls(h);
                self.filter(h);
                focus = if focus == PLACES { PLACES } else { self.list() };
            }
            Ok(Reply::Picked(paths)) => {
                self.finish(h, paths);
                return;
            }
            Err(error) => {
                self.controls(h);
                set(h, STATUS, error);
                if self.dirty || self.current.is_none() {
                    focus = LOCATION;
                }
            }
        }
        let place = self
            .places
            .iter()
            .position(|p| Some(&p.path) == self.current.as_ref());
        msg(h, PLACES, LB_SETCURSEL, place.unwrap_or(usize::MAX), 0);
        if !matches!(focus_id(h), 2 | WINDOWS) || pending.focus == 0 || pending.focus == WINDOWS {
            focus_control(h, focus);
        }
    }
    fn set_location(&mut self, h: HWND, path: &Path) {
        let _ = unsafe { SetDlgItemTextW(h, LOCATION, &HSTRING::from(path.as_os_str())) };
        msg(h, LOCATION, EM_SETSEL, usize::MAX, -1);
        self.dirty = false;
    }
    fn filter(&mut self, h: HWND) {
        self.query = field_text(h, FILTER).to_string_lossy().to_lowercase();
        self.visible.clear();
        self.cursor = 0;
        msg(h, self.list(), LB_RESETCONTENT, 0, 0);
        self.populate(h);
    }
    // Bound each slice of native list work so large folders still allow
    // keyboard navigation, filtering and cancellation.
    fn populate(&mut self, h: HWND) {
        let end = (self.cursor + 512).min(self.rows.len());
        for index in self.cursor..end {
            let row = &self.rows[index];
            if row.key.contains(&self.query) {
                if insert(h, self.list(), &row.label) < 0 {
                    let _ = unsafe { KillTimer(Some(h), TIMER) };
                    set(
                        h,
                        STATUS,
                        "Can’t list every item. Narrow the filter or browse in Windows.",
                    );
                    return;
                }
                if let Some(kiln) = self.catalog.as_ref().filter(|_| !row.dir) {
                    let kind = kiln
                        .registry()
                        .format_of(Path::new(&row.name))
                        .map(|f| f.kind);
                    let glyph = super::super::render::kind_glyph(kind);
                    msg(
                        h,
                        self.list(),
                        LB_SETITEMDATA,
                        self.visible.len(),
                        glyph as isize,
                    );
                }
                self.visible.push(index);
            }
        }
        self.cursor = end;
        if end < self.rows.len() {
            set(h, STATUS, "Loading…");
            self.tick(h);
        } else {
            let _ = unsafe { KillTimer(Some(h), TIMER) };
            self.status(h);
        }
    }
    fn selected(&self, h: HWND) -> Vec<&Entry> {
        let indices = if self.list() == MULTI {
            let count = msg(h, MULTI, LB_GETSELCOUNT, 0, 0);
            if count <= 0 {
                return vec![];
            }
            let mut selected = vec![0i32; count as usize];
            let got = msg(
                h,
                MULTI,
                LB_GETSELITEMS,
                selected.len(),
                selected.as_mut_ptr() as isize,
            );
            selected.truncate(got.max(0) as usize);
            selected
        } else {
            vec![msg(h, SINGLE, LB_GETCURSEL, 0, 0) as i32]
        };
        indices
            .into_iter()
            .filter_map(|i| self.visible.get(i as usize).map(|&n| &self.rows[n]))
            .collect()
    }
    fn status(&self, h: HWND) {
        let selected = self.selected(h);
        let s = match selected.as_slice() {
            [row] => row.name.to_string_lossy().into_owned(),
            [] if self.visible.is_empty() && !self.query.is_empty() => {
                "No matches. Clear the filter to see all items.".into()
            }
            [] if self.visible.is_empty() => match self.mode {
                Mode::Folder => "No subfolders.",
                Mode::Files => "This folder is empty.",
                Mode::Program => "No programs in this folder.",
            }
            .into(),
            [] => String::new(),
            many => format!("{} selected", many.len()),
        };
        set(h, STATUS, &s);
    }
    fn address(&mut self, h: HWND) {
        let raw = field_text(h, LOCATION);
        // Explorer’s Copy as path wraps a path in quotes.
        let path = raw
            .to_str()
            .and_then(|s| s.strip_prefix('"')?.strip_suffix('"'))
            .map(Path::new)
            .unwrap_or_else(|| Path::new(&raw));
        let target = if path.is_absolute() {
            Some(path.to_owned())
        } else {
            self.current.as_ref().map(|dir| dir.join(path))
        };
        let Some(target) = target.filter(|p| p.is_absolute() && !path.as_os_str().is_empty())
        else {
            set(h, STATUS, "Enter a folder or a full path.");
            return;
        };
        self.begin(h, Job::Address(target), false);
    }
    fn accept(&mut self, h: HWND, enter: bool) {
        if self.dirty || focus_id(h) == LOCATION {
            self.address(h);
            return;
        }
        let Some(dir) = self.current.as_ref() else {
            return;
        };
        let selected = self.selected(h);
        let job = match selected.as_slice() {
            [row] if row.dir && (enter || self.mode != Mode::Folder) => {
                Job::Visit(dir.join(&row.name))
            }
            [] if self.mode == Mode::Folder => Job::Choose(vec![dir.clone()]),
            [] => {
                set(h, STATUS, "Choose a file first.");
                return;
            }
            many if many.len() > 1 && many.iter().any(|r| r.dir) => {
                set(h, STATUS, "Select files only, or open one folder.");
                return;
            }
            rows => Job::Choose(rows.iter().map(|r| dir.join(&r.name)).collect()),
        };
        self.begin(h, job, false);
    }
    fn finish(&mut self, h: HWND, paths: Vec<PathBuf>) {
        self.result = paths;
        let _ = unsafe { EndDialog(h, 1) };
    }
    fn command(&mut self, h: HWND, id: i32, code: u32) {
        match id {
            2 => {
                let _ = unsafe { EndDialog(h, 0) };
            }
            WINDOWS => {
                if let Some(paths) =
                    system::browse_windows(h, &self.title, self.mode, self.current.as_deref())
                {
                    if self.mode == Mode::Program
                        && paths
                            .iter()
                            .any(|p| !p.extension().is_some_and(|s| s.eq_ignore_ascii_case("exe")))
                    {
                        set(h, STATUS, "Choose a program ending in .exe.");
                        return;
                    }
                    self.finish(h, paths);
                }
            }
            _ if self.task.is_some() => {}
            1 => self.accept(h, false),
            BACK => {
                if let Some(prev) = self.history.last() {
                    self.begin(h, Job::Visit(prev.clone()), true);
                }
            }
            UP => {
                if let Some(dir) = self.current.as_deref().and_then(Path::parent) {
                    self.begin(h, Job::Visit(dir.to_owned()), false);
                }
            }
            GO => self.address(h),
            ALL_FILES if self.mode == Mode::Files => {
                if self.cursor < self.rows.len() {
                    set(
                        h,
                        STATUS,
                        "Still loading. Select all once the folder is ready.",
                    );
                    return;
                }
                let first = self.visible.partition_point(|&i| self.rows[i].dir);
                msg(h, MULTI, LB_SETSEL, 0, -1);
                if first < self.visible.len() {
                    msg(
                        h,
                        MULTI,
                        LB_SELITEMRANGEEX,
                        first,
                        self.visible.len() as isize - 1,
                    );
                }
                self.status(h);
            }
            LOCATION if code == EN_CHANGE => {
                self.dirty = self.current.as_deref() != Some(Path::new(&field_text(h, LOCATION)));
                self.controls(h);
                set(h, STATUS, "");
            }
            PLACES if code == LBN_SELCHANGE => {
                let i = msg(h, PLACES, LB_GETCURSEL, 0, 0) as usize;
                if let Some(place) = self.places.get(i) {
                    self.begin(h, Job::Visit(place.path.clone()), false);
                }
            }
            SINGLE | MULTI if code == LBN_SELCHANGE => {
                if self.dirty {
                    if let Some(path) = self.current.clone() {
                        self.set_location(h, &path);
                    }
                    self.controls(h);
                }
                self.status(h);
            }
            SINGLE | MULTI if code == LBN_DBLCLK => self.accept(h, true),
            FILTER if code == EN_CHANGE => self.filter(h),
            NEW_FOLDER => {
                if let Some(path) = self
                    .current
                    .as_deref()
                    .and_then(|parent| new_folder(h, parent))
                {
                    self.begin(h, Job::Create(path), false);
                }
            }
            _ => {}
        }
    }
}

impl Drop for Picker {
    fn drop(&mut self) {
        if let Some(pending) = self.task.take() {
            pending.cancel.cancel();
        }
    }
}

// The dialog manager handles Tab, mnemonics, Esc and default buttons.
// Only intercept picker shortcuts on controls owned by this window.
unsafe extern "system" fn keys(
    c: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    id: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::{
        Foundation::LRESULT,
        UI::{Input::KeyboardAndMouse::*, Shell::DefSubclassProc},
    };
    let id = id as i32;
    let list = matches!(id, MULTI | SINGLE);
    let key = VIRTUAL_KEY(w.0 as u16);
    if list && m == WM_GETDLGCODE && key == VK_RETURN {
        return LRESULT(DefSubclassProc(c, m, w, l).0 | DLGC_WANTMESSAGE as isize);
    }
    if m == WM_KEYDOWN {
        if let Ok(h) = GetParent(c) {
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let command = match key {
                VK_RETURN if list => id as usize | ((LBN_DBLCLK as usize) << 16),
                VK_BACK if list => UP as usize,
                VK_F5 => GO as usize,
                VK_A if ctrl && id == MULTI => ALL_FILES as usize,
                VK_L | VK_F if ctrl => {
                    focus_control(h, if key == VK_L { LOCATION } else { FILTER });
                    return LRESULT(0);
                }
                _ => return DefSubclassProc(c, m, w, l),
            };
            SendMessageW(
                h,
                WM_COMMAND,
                Some(WPARAM(command)),
                Some(LPARAM(c.0 as isize)),
            );
            return LRESULT(0);
        }
    }
    if m == WM_CHAR && (matches!(w.0, 6 | 12) || (list && matches!(w.0, 1 | 8 | 13))) {
        return LRESULT(0);
    }
    DefSubclassProc(c, m, w, l)
}

// Tell the accessibility proxy that the file list supports an extended
// selection. A single-choice list (folder or helper) needs no override.
unsafe fn multiple(h: HWND, on: bool) {
    use windows::Win32::{
        System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
        UI::Accessibility::{
            CAccPropServices, IAccPropServices,
            Selection_CanSelectMultiple_Property_GUID as PROPERTY,
        },
    };
    let Ok(list) = GetDlgItem(Some(h), MULTI) else {
        return;
    };
    let Ok(props): windows::core::Result<IAccPropServices> =
        CoCreateInstance(&CAccPropServices, None, CLSCTX_INPROC_SERVER)
    else {
        return;
    };
    if on {
        let _ = props.SetHwndProp(
            list,
            OBJID_CLIENT.0 as u32,
            0,
            PROPERTY,
            &super::super::uia::var_bool(true),
        );
    } else {
        let _ = props.ClearHwndProps(list, OBJID_CLIENT.0 as u32, 0, &[PROPERTY]);
    }
}

pub(super) unsafe extern "system" fn dialog(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> isize {
    if let Some(v) = skin::message(h, m, w, l) {
        return v;
    }
    if m == WM_INITDIALOG {
        SetWindowLongPtrW(h, GWLP_USERDATA, l.0);
    }
    if m == WM_DESTROY {
        multiple(h, false);
    }
    if !matches!(m, WM_INITDIALOG | WM_COMMAND | WM_TIMER | WM_CLOSE) {
        return 0;
    }
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const RefCell<Picker>;
    let Some(cell) = ptr.as_ref() else { return 0 };
    let Ok(mut picker) = cell.try_borrow_mut() else {
        return 0;
    };
    match m {
        WM_INITDIALOG => picker.init(h),
        WM_TIMER if w.0 == TIMER => picker.poll(h),
        WM_COMMAND => picker.command(h, (w.0 & 0xffff) as i32, (w.0 >> 16) as u32),
        WM_CLOSE => picker.command(h, 2, 0),
        _ => return 0,
    }
    1
}

fn new_folder(owner: HWND, parent: &Path) -> Option<PathBuf> {
    let state = RefCell::new((parent.to_owned(), None::<PathBuf>));
    let result = unsafe {
        skin::scale::show(
            GetModuleHandleW(None).ok().map(Into::into),
            PCWSTR(315usize as *const u16),
            Some(owner),
            Some(folder_dialog),
            LPARAM(&state as *const _ as isize),
        )
    };
    if result == 1 {
        state.into_inner().1
    } else {
        None
    }
}
pub(super) unsafe extern "system" fn folder_dialog(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> isize {
    if let Some(v) = skin::message(h, m, w, l) {
        return v;
    }
    match m {
        WM_INITDIALOG => {
            SetWindowLongPtrW(h, GWLP_USERDATA, l.0);
            skin::init(h);
        }
        WM_CLOSE => {
            let _ = EndDialog(h, 0);
        }
        WM_COMMAND if w.0 & 0xffff == 2 => {
            let _ = EndDialog(h, 0);
        }
        WM_COMMAND if w.0 & 0xffff == 1 => {
            let ptr =
                GetWindowLongPtrW(h, GWLP_USERDATA) as *const RefCell<(PathBuf, Option<PathBuf>)>;
            let Some(state) = ptr.as_ref() else { return 0 };
            let Ok(mut data) = state.try_borrow_mut() else {
                return 0;
            };
            let name = field_text(h, NAME);
            match browse::folder_path(&data.0, &name.to_string_lossy()) {
                Ok(path) => {
                    data.1 = Some(path);
                    let _ = EndDialog(h, 1);
                }
                Err(error) => set(h, STATUS, error),
            }
        }
        _ => return 0,
    }
    1
}
