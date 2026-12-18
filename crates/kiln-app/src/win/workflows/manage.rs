//! Editor controls shared by the saved library and previous versions.
use super::*;

pub(super) enum Panel<'a> {
    Library(Library<'a>),
    Folders(rules::FolderList<'a>),
}

impl Panel<'_> {
    pub(super) fn resource(&self) -> PCWSTR {
        let id = match self {
            Self::Library(_) => 316usize,
            Self::Folders(_) => 317usize,
        };
        PCWSTR(id as *const u16)
    }
}

// The editor owns the state throughout the modal call. It is already outside
// the main App borrow, and the dialog procedure rejects reentrant mutations.
pub(super) fn open(owner: HWND, state: &RefCell<Panel<'_>>) -> Result<(), String> {
    let template = state.borrow().resource();
    let result = unsafe {
        skin::scale::show(
            GetModuleHandleW(None).ok().map(Into::into),
            template,
            Some(owner),
            Some(controls),
            LPARAM(std::ptr::from_ref(state) as isize),
        )
    };
    if result < 0 {
        return Err("Couldn't open the workflow controls.".into());
    }
    Ok(())
}

pub(super) unsafe extern "system" fn controls(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> isize {
    if let Some(v) = skin::message(h, m, w, l) {
        return v;
    }
    if m == WM_INITDIALOG {
        skin::init(h);
        SetWindowLongPtrW(h, GWLP_USERDATA, l.0);
    }
    if m == WM_CLOSE || (m == WM_COMMAND && w.0 & 0xffff == 2) {
        let _ = KillTimer(Some(h), WATCH_STATUS);
        let _ = EndDialog(h, 0);
        return 1;
    }
    if !matches!(m, WM_INITDIALOG | WM_COMMAND | WM_TIMER) {
        return 0;
    }
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const RefCell<Panel<'_>>;
    let Some(cell) = ptr.as_ref() else { return 0 };
    let Ok(mut state) = cell.try_borrow_mut() else {
        return 0;
    };
    let (id, code) = (w.0 & 0xffff, w.0 >> 16);
    let ask = |message: &str, action: &str| notice::proceed(h, message, action, "Cancel");
    let (message, result) = match &mut *state {
        Panel::Library(lib) => (
            609,
            match m {
                WM_INITDIALOG => lib.fill(h),
                WM_COMMAND => lib.command(h, id, code, ask),
                _ => return 0,
            },
        ),
        Panel::Folders(list) => (
            616,
            match m {
                WM_INITDIALOG => {
                    list.draw(h);
                    if SetTimer(Some(h), WATCH_STATUS, 500, None) == 0 {
                        Err("Couldn't start automatic updates for folder rules.".into())
                    } else {
                        Ok(())
                    }
                }
                WM_TIMER if w.0 == WATCH_STATUS => {
                    list.draw(h);
                    Ok(())
                }
                WM_COMMAND => list.command(h, id, code, ask),
                _ => return 0,
            },
        ),
    };
    if let Err(error) = result {
        set(h, message, &error);
    }
    1
}

pub(super) struct Library<'a> {
    pub editor: &'a Editor,
    pub saved: Vec<Workflow>,
    pub older: Vec<(u128, Workflow)>,
    pub selected: Option<String>,
    pub changed: bool,
}

fn row(f: &Workflow) -> String {
    let pin = if f.pinned { "   ·   Pinned" } else { "" };
    format!("{}{pin}   ·   {}", f.name, f.summary())
}

impl<'a> Library<'a> {
    pub fn new(editor: &'a Editor) -> Self {
        let selected = editor
            .selected
            .checked_sub(1)
            .and_then(|i| editor.flows.get(i))
            .map(|f| f.name.clone());
        Self {
            editor,
            saved: vec![],
            older: vec![],
            selected,
            changed: false,
        }
    }
    pub fn fill(&mut self, h: HWND) -> Result<(), String> {
        let e = self.editor;
        let (flows, errors) = load_library(&e.kiln, &e.library)?;
        // Keep both lists aligned with their indexes if a refresh fails.
        let older = Workflow::versions(&e.kiln, &e.library)?;
        self.saved = flows;
        self.older = older;
        msg(h, 601, LB_RESETCONTENT, 0, 0);
        msg(h, 602, LB_RESETCONTENT, 0, 0);
        let mut selected = 0;
        for (i, f) in self.saved.iter().enumerate() {
            append(h, 601, &row(f));
            if self.selected.as_ref() == Some(&f.name) {
                selected = i;
            }
        }
        for (i, (_, f)) in self.older.iter().enumerate() {
            append(
                h,
                602,
                &format!("{}   ·   {}", self.older.len() - i, row(f)),
            );
        }
        msg(h, 601, LB_SETCURSEL, selected, 0);
        msg(h, 602, LB_SETCURSEL, 0, 0);
        self.select_saved(h);
        self.select_version(h);
        set(
            h,
            609,
            errors.first().map_or(
                if self.saved.is_empty() {
                    "No saved workflows."
                } else {
                    ""
                },
                String::as_str,
            ),
        );
        Ok(())
    }
    fn saved_at(&self, h: HWND) -> Option<&Workflow> {
        self.saved.get(msg(h, 601, LB_GETCURSEL, 0, 0) as usize)
    }
    fn older_at(&self, h: HWND) -> Option<&Workflow> {
        self.older
            .get(msg(h, 602, LB_GETCURSEL, 0, 0) as usize)
            .map(|(_, f)| f)
    }
    fn select_saved(&self, h: HWND) {
        let f = self.saved_at(h);
        set(h, 603, f.map_or("", |f| &f.name));
        for id in [603, 604, 605, 606] {
            if f.is_none() {
                transfer_focus(h, id, 602);
            }
            enable(h, id, f.is_some());
        }
    }
    fn select_version(&self, h: HWND) {
        let f = self.older_at(h);
        enable(h, 608, f.is_some());
        let index = msg(h, 602, LB_GETCURSEL, 0, 0) as usize;
        let label = self.older.get(index).map_or_else(
            || "No previous versions.".to_string(),
            |(stamp, _)| {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos();
                match now.saturating_sub(*stamp) / 60_000_000_000 {
                    0 => "Backed up just now".into(),
                    1 => "Backed up a minute ago".into(),
                    n @ 2..=59 => format!("Backed up {n} minutes ago"),
                    60..=119 => "Backed up an hour ago".into(),
                    n @ 120..=1439 => format!("Backed up {} hours ago", n / 60),
                    1440..=2879 => "Backed up yesterday".into(),
                    n => format!("Backed up {} days ago", n / 1440),
                }
            },
        );
        set(h, 607, &label);
    }
    fn finish(&mut self, h: HWND, name: Option<String>, message: &str) -> Result<(), String> {
        self.changed = true;
        self.selected = name;
        self.fill(h)?;
        set(h, 609, message);
        Ok(())
    }
    pub fn command(
        &mut self,
        h: HWND,
        id: usize,
        code: usize,
        ask: impl FnOnce(&str, &str) -> bool,
    ) -> Result<(), String> {
        let e = self.editor;
        match id {
            601 if code == LBN_SELCHANGE as usize => self.select_saved(h),
            602 if code == LBN_SELCHANGE as usize => self.select_version(h),
            604..=606 => {
                let f = self.saved_at(h).ok_or("Choose a saved workflow.")?;
                if id == 606 {
                    let question = format!(
                        "Delete “{}”? You can restore it from Previous versions. Existing folder rules and converted files will stay in place.",
                        f.name
                    );
                    if ask(&question, "Delete") {
                        f.archive(&e.kiln, &e.library)?;
                        let keep = self.selected.clone().filter(|name| name != &f.name);
                        self.finish(h, keep, "Moved to Previous versions.")?;
                    }
                    return Ok(());
                }
                let name = get(h, 603);
                if name == f.name {
                    return Err("Enter a different name.".into());
                }
                let message = if id == 604 {
                    f.rename(&e.kiln, &e.library, name.clone())?;
                    "Renamed."
                } else {
                    let mut copy = f.clone();
                    copy.name = name.clone();
                    copy.save(&e.kiln, &e.library)?;
                    "Duplicated."
                };
                self.finish(h, Some(name), message)?;
            }
            608 => {
                let mut f = self
                    .older_at(h)
                    .ok_or("Choose a previous version.")?
                    .clone();
                if let Some(current) = self
                    .saved
                    .iter()
                    .find(|s| s.name.eq_ignore_ascii_case(&f.name))
                {
                    // Windows resolved this archive to the current file.
                    // Keep its spelling and let revise verify the exact version.
                    f.name.clone_from(&current.name);
                    if &f == current {
                        return Err("This version is already current.".into());
                    }
                    if !ask(
                        &format!("Restore “{}”? Kiln will keep the current version.", f.name),
                        "Restore",
                    ) {
                        return Ok(());
                    }
                    f.revise(&e.kiln, &e.library, current)?;
                } else {
                    f.save(&e.kiln, &e.library)?;
                }
                self.finish(h, Some(f.name), "Restored.")?;
            }
            _ => {}
        }
        Ok(())
    }
}
