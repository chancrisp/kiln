//! Batch actions always use the files actually returned by this process.
//! History on disk is never authority to recycle or hand files to other apps.
use super::{activity::Record, *};
use windows::Win32::{
    Foundation::LRESULT,
    UI::Shell::{DefSubclassProc, SetWindowSubclass},
};
pub(super) struct Results {
    pub(super) items: Vec<Record>,
    pub(super) retry: Option<usize>,
}
const DRAG: u32 = WM_APP + 71;
pub(super) fn choose(owner: HWND, items: Vec<Record>) -> Result<Option<Record>, String> {
    let state = RefCell::new(Results { items, retry: None });
    let result = unsafe {
        skin::scale::show(
            GetModuleHandleW(None).ok().map(Into::into),
            PCWSTR(312usize as *const u16),
            Some(owner),
            Some(dialog),
            LPARAM(&state as *const _ as isize),
        )
    };
    if result < 0 {
        return Err("Couldn't show the results.".into());
    }
    let mut state = state.into_inner();
    Ok(state.retry.map(|i| state.items.remove(i)))
}
unsafe extern "system" fn drag(
    w: HWND,
    m: u32,
    a: WPARAM,
    b: LPARAM,
    _: usize,
    parent: usize,
) -> LRESULT {
    if m == WM_LBUTTONDOWN {
        return SendMessageW(HWND(parent as *mut _), DRAG, None, None);
    }
    DefSubclassProc(w, m, a, b)
}
fn details(h: HWND, r: &Record) {
    let mut lines: Vec<_> = r
        .folders(false)
        .iter()
        .map(|dir| dir.display().to_string())
        .collect();
    for row in &r.rows {
        lines.push(format!(
            "{} · {}",
            row.source.path.display(),
            kiln_core::about(row.source.bytes)
        ));
        if let Some(e) = &row.error {
            lines.push(format!("    {e}"))
        }
        for file in &row.outputs {
            lines.push(if row.live() && !file.verified() {
                format!("    {} · Couldn't verify", file.path.display())
            } else {
                format!(
                    "    {} · {}",
                    file.path.display(),
                    kiln_core::about(file.bytes)
                )
            })
        }
    }
    set(h, 302, &lines.join("\r\n"));
    let has = !r.outputs().is_empty();
    let retry = (r.flow.is_some() || r.fit_limit.is_some()) && !r.retry().is_empty();
    for (id, on) in [(303, retry), (304, has), (305, has), (306, has)] {
        // Undo turns itself off. Leave the keyboard on the list.
        if !on {
            transfer_focus(h, id, 301);
        }
        enable(h, id, on);
    }
    set(
        h,
        307,
        if r.is_from_history() {
            "Saved history. Only unchanged inputs can be retried."
        } else if has && r.has_earlier_outputs() {
            "Only this session’s results can be shared or undone."
        } else if r.has_unverified() {
            "Results Kiln couldn't verify can't be shared or undone."
        } else if has {
            "Drag the results or copy them to paste into another app."
        } else {
            ""
        },
    );
}
fn going_to(folders: &[&std::path::Path]) -> String {
    const SHOWN: usize = 4;
    if let [only] = folders {
        return format!("New results go to {}.", only.display());
    }
    let mut text = "New results go to:".to_owned();
    for dir in folders.iter().take(SHOWN) {
        text.push_str(&format!("\r\n{}", dir.display()));
    }
    match folders.len().saturating_sub(SHOWN) {
        0 => {}
        1 => text.push_str("\r\n1 more folder"),
        n => text.push_str(&format!("\r\n{n} more folders")),
    }
    text
}
impl Results {
    fn act(&mut self, h: HWND, id: usize, code: usize) {
        if id == 2 {
            let _ = unsafe { EndDialog(h, 0) };
            return;
        }
        let i = msg(h, 301, LB_GETCURSEL, 0, 0) as usize;
        let Some(r) = self.items.get(i) else { return };
        if id == 301 && code == LBN_SELCHANGE as usize {
            details(h, r);
            return;
        }
        if id == 303 {
            let n = r.retry().len();
            let noun = if n == 1 { "file" } else { "files" };
            if n > 0
                && confirm(
                    h,
                    &format!(
                        "Retry {n} unfinished {noun} with {}? {}",
                        r.name,
                        going_to(&r.folders(true))
                    ),
                )
            {
                self.retry = Some(i);
                let _ = unsafe { EndDialog(h, 1) };
            }
            return;
        }
        if !matches!(id, 304..=306) {
            return;
        }
        let files = r.outputs();
        if files.is_empty() {
            set(h, 307, "These results changed or are no longer available.");
            return;
        }
        if id == 304 {
            let noun = if files.len() == 1 {
                "result"
            } else {
                "results"
            };
            let question = format!(
                "Move {} unchanged {noun} to the Recycle Bin? Original files stay where they are.",
                files.len()
            );
            if !confirm(h, &question) {
                return;
            }
            if files != r.outputs() {
                set(h, 307, "The files changed. Review the results again.");
                return;
            }
            let ok = system::recycle(h, &files);
            details(h, r);
            set(
                h,
                307,
                if ok {
                    "Moved the results to the Recycle Bin."
                } else {
                    "Some results could not be moved."
                },
            );
        } else {
            let clipboard = id == 305 || code == 0;
            let result = super::super::drag_out::copy_results(h, &files, clipboard);
            set(
                h,
                307,
                match (result, clipboard) {
                    (Err(_), _) => "Couldn't share these files.",
                    (Ok(()), true) => "Files copied.",
                    _ => "",
                },
            );
        }
    }
}
pub(super) unsafe extern "system" fn dialog(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> isize {
    if let Some(v) = skin::message(h, m, w, l) {
        return v;
    }
    if !matches!(m, WM_INITDIALOG | WM_COMMAND | WM_CLOSE | DRAG) {
        return 0;
    }
    if m == WM_INITDIALOG {
        skin::init(h);
        SetWindowLongPtrW(h, GWLP_USERDATA, l.0);
    }
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const RefCell<Results>;
    let Some(cell) = ptr.as_ref() else { return 0 };
    let Ok(mut results) = cell.try_borrow_mut() else {
        return 0;
    };
    match m {
        WM_INITDIALOG => {
            for r in &results.items {
                append(h, 301, &r.label());
            }
            msg(h, 301, LB_SETCURSEL, 0, 0);
            if let Some(r) = results.items.first() {
                details(h, r)
            }
            if let Ok(button) = GetDlgItem(Some(h), 306) {
                let _ = SetWindowSubclass(button, Some(drag), 1, h.0 as usize);
            }
        }
        WM_CLOSE => results.act(h, 2, 0),
        DRAG => results.act(h, 306, 1),
        _ => results.act(h, w.0 & 0xffff, w.0 >> 16),
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_retry_names_every_folder_it_saves_to() {
        let dirs: Vec<_> = (0..6)
            .map(|i| PathBuf::from(format!("folder{i}")))
            .collect();
        let dirs: Vec<_> = dirs.iter().map(PathBuf::as_path).collect();
        assert_eq!(going_to(&dirs[..1]), "New results go to folder0.");
        let two = going_to(&dirs[..2]);
        assert!(two.contains("folder0") && two.ends_with("folder1"), "{two}");
        assert!(going_to(&dirs).ends_with("folder3\r\n2 more folders"));
    }
}
